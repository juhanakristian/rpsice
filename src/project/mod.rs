//! Project persistence and app settings.
//!
//! Projects are versioned JSON. The netlist is generated from the
//! schematic, never stored. Version 2 adds net labels and analysis
//! settings; version 1 files still load with defaults for both. Custom
//! models and extra directives are only written when a project has some.

use std::path::Path;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::analysis::Analyses;
use crate::models::ModelStore;
use crate::schematic::Schematic;

pub mod settings;

pub use settings::Settings;

/// Bump when the on-disk shape changes; [`from_json`] refuses newer files.
pub const CURRENT_FORMAT_VERSION: u32 = 2;

#[derive(Debug, Serialize, Deserialize)]
struct ProjectFile {
    format_version: u32,
    schematic: Schematic,
    #[serde(default)]
    analyses: Analyses,
    #[serde(default, skip_serializing_if = "ModelStore::is_empty")]
    models: ModelStore,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    directives: String,
}

/// A saved project: the drawing, its analysis configuration and its own
/// device models.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Project {
    pub schematic: Schematic,
    pub analyses: Analyses,
    pub models: ModelStore,
    /// Extra SPICE directives for the deck.
    pub directives: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("not a valid rspice project file: {0}")]
    Parse(String),
    #[error(
        "project format version {0} is newer than this app supports \
         (max {CURRENT_FORMAT_VERSION}); update rspice to open it"
    )]
    UnsupportedVersion(u32),
}

/// Serialize a project as a versioned document.
pub fn to_json(project: &Project) -> String {
    let file = ProjectFile {
        format_version: CURRENT_FORMAT_VERSION,
        schematic: project.schematic.clone(),
        analyses: project.analyses.clone(),
        models: project.models.clone(),
        directives: project.directives.clone(),
    };
    serde_json::to_string_pretty(&file).expect("project serializes")
}

/// Parse a project document. Version 1 files get empty labels and default
/// analyses.
pub fn from_json(text: &str) -> Result<Project, ProjectError> {
    let file: ProjectFile =
        serde_json::from_str(text).map_err(|e| ProjectError::Parse(e.to_string()))?;
    if file.format_version > CURRENT_FORMAT_VERSION {
        return Err(ProjectError::UnsupportedVersion(file.format_version));
    }
    Ok(Project {
        schematic: file.schematic,
        analyses: file.analyses,
        models: file.models,
        directives: file.directives,
    })
}

/// Write a project file, creating parent directories as needed.
pub fn save(path: &Path, project: &Project) -> anyhow::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    std::fs::write(path, to_json(project)).with_context(|| format!("writing {}", path.display()))
}

/// Read and parse a project file.
pub fn load(path: &Path) -> anyhow::Result<Project> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    from_json(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
}

/// The last saved/loaded state; a project is dirty when it differs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Baseline {
    project: Project,
}

impl Baseline {
    pub fn new(project: Project) -> Self {
        Self { project }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn is_dirty(&self, current: &Project) -> bool {
        current != &self.project
    }

    /// Mark a newly saved or loaded state as the clean baseline.
    pub fn update(&mut self, project: Project) {
        self.project = project;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::AcAnalysis;
    use crate::schematic::{ComponentKind, Rotation};

    fn sample() -> Project {
        let mut schematic = Schematic::new();
        schematic.add_component(ComponentKind::VoltageSource, (0, 0));
        let r = schematic.add_component(ComponentKind::Resistor, (10, 0));
        schematic.component_mut(r).unwrap().rotation = Rotation::R90;
        schematic.add_component(ComponentKind::Ground, (0, 3));
        assert!(schematic.add_wire((0, -3), (10, -3)).is_some());
        assert!(schematic.add_wire((10, -3), (10, 0)).is_some());
        schematic.add_label("in", (5, -3));
        Project {
            schematic,
            analyses: Analyses {
                ac: AcAnalysis {
                    enabled: true,
                    stop: "10meg".to_string(),
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn directives_round_trip_and_mark_the_project_dirty() {
        let mut project = sample();
        assert!(!to_json(&project).contains("directives"));
        project.directives = "* note\n\n.options reltol=1e-4\n".to_string();
        assert_eq!(from_json(&to_json(&project)).unwrap(), project);
        assert!(Baseline::new(sample()).is_dirty(&project));
    }

    #[test]
    fn custom_models_round_trip() {
        let mut project = sample();
        assert!(!to_json(&project).contains("models"));
        project
            .models
            .save(None, ".model Red D(IS=1e-20\n+ N=1.8)")
            .unwrap();
        let restored = from_json(&to_json(&project)).unwrap();
        assert_eq!(restored, project);
        assert!(Baseline::new(sample()).is_dirty(&project));

        let broken = to_json(&project).replace("N=1.8)", "N=1.8");
        let error = from_json(&broken).unwrap_err().to_string();
        assert!(error.contains("model 'Red'"), "{error}");
    }

    #[test]
    fn json_carries_the_current_format_version() {
        let text = to_json(&sample());
        assert!(text.contains("\"format_version\": 2"), "{text}");
    }

    #[test]
    fn round_trip_preserves_schematic_labels_and_analyses() {
        let original = sample();
        let restored = from_json(&to_json(&original)).expect("valid project");
        assert_eq!(restored, original);
        assert_eq!(restored.schematic.labels().len(), 1);
        assert!(restored.analyses.ac.enabled);

        let mut restored = restored;
        let id = restored
            .schematic
            .add_component(ComponentKind::Capacitor, (0, 10));
        assert!(original.schematic.components().iter().all(|c| c.id != id));
    }

    #[test]
    fn save_and_load_round_trip_through_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("demo.json");
        let original = sample();
        save(&path, &original).expect("save");
        assert_eq!(load(&path).expect("load"), original);
    }

    #[test]
    fn v1_projects_load_with_defaults() {
        let mut value: serde_json::Value = serde_json::from_str(&to_json(&sample())).expect("json");
        value["format_version"] = 1.into();
        value.as_object_mut().unwrap().remove("analyses");
        value["schematic"].as_object_mut().unwrap().remove("labels");
        let project = from_json(&value.to_string()).expect("v1 loads");

        assert!(project.schematic.labels().is_empty());
        assert_eq!(project.analyses, Analyses::default());
        assert_eq!(project.schematic.components().len(), 3);
    }

    #[test]
    fn newer_format_version_is_rejected() {
        let text = to_json(&sample()).replace("\"format_version\": 2", "\"format_version\": 99");
        match from_json(&text) {
            Err(ProjectError::UnsupportedVersion(99)) => {}
            other => panic!("expected UnsupportedVersion, got {other:?}"),
        }
    }

    #[test]
    fn garbage_is_a_parse_error() {
        assert!(matches!(
            from_json("{\"format_version\": 2, \"schematic\": 5}"),
            Err(ProjectError::Parse(_))
        ));
    }

    #[test]
    fn baseline_detects_schematic_and_analysis_changes() {
        let saved = sample();
        let mut baseline = Baseline::new(saved.clone());
        assert!(!baseline.is_dirty(&saved));

        let mut edited = saved.clone();
        edited.schematic.add_label("out", (10, -1));
        assert!(baseline.is_dirty(&edited));

        // Undoing back to the saved snapshot is clean again.
        assert!(!baseline.is_dirty(&saved));

        let mut analysis_edit = saved.clone();
        analysis_edit.analyses.ac.enabled = false;
        assert!(baseline.is_dirty(&analysis_edit));

        baseline.update(analysis_edit.clone());
        assert!(!baseline.is_dirty(&analysis_edit));
        assert!(baseline.is_dirty(&saved));
    }
}
