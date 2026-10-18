//! Project persistence and app settings.
//!
//! Projects are versioned JSON. The netlist is generated from the
//! schematic, never stored.

use std::path::Path;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::schematic::Schematic;

pub mod settings;

pub use settings::Settings;

/// Bump when the on-disk shape changes; [`from_json`] refuses newer files.
pub const CURRENT_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct ProjectFile {
    format_version: u32,
    schematic: Schematic,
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

/// Serialize a schematic as a versioned project document.
pub fn to_json(schematic: &Schematic) -> String {
    let file = ProjectFile {
        format_version: CURRENT_FORMAT_VERSION,
        schematic: schematic.clone(),
    };
    serde_json::to_string_pretty(&file).expect("schematic serializes")
}

/// Parse a project document back into a schematic.
pub fn from_json(text: &str) -> Result<Schematic, ProjectError> {
    let file: ProjectFile =
        serde_json::from_str(text).map_err(|e| ProjectError::Parse(e.to_string()))?;
    if file.format_version > CURRENT_FORMAT_VERSION {
        return Err(ProjectError::UnsupportedVersion(file.format_version));
    }
    Ok(file.schematic)
}

/// Write a project file, creating parent directories as needed.
pub fn save(path: &Path, schematic: &Schematic) -> anyhow::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    std::fs::write(path, to_json(schematic)).with_context(|| format!("writing {}", path.display()))
}

/// Read and parse a project file.
pub fn load(path: &Path) -> anyhow::Result<Schematic> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    from_json(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::{ComponentKind, Rotation};

    fn sample() -> Schematic {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::VoltageSource, (0, 0));
        let r = s.add_component(ComponentKind::Resistor, (10, 0));
        s.component_mut(r).unwrap().rotation = Rotation::R90;
        s.add_component(ComponentKind::Ground, (0, 3));
        assert!(s.add_wire((0, -3), (10, -3)).is_some());
        assert!(s.add_wire((10, -3), (10, 0)).is_some());
        s
    }

    #[test]
    fn json_carries_a_format_version() {
        let text = to_json(&sample());
        assert!(text.contains("\"format_version\": 1"), "{text}");
    }

    #[test]
    fn round_trip_preserves_the_schematic_exactly() {
        let original = sample();
        let restored = from_json(&to_json(&original)).expect("valid project");
        assert_eq!(restored, original);
        // Ids keep advancing after a round trip, so nothing collides.
        let mut restored = restored;
        let id = restored.add_component(ComponentKind::Capacitor, (0, 10));
        assert!(original.components().iter().all(|c| c.id != id));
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
    fn newer_format_version_is_rejected() {
        let text = to_json(&sample()).replace("\"format_version\": 1", "\"format_version\": 99");
        match from_json(&text) {
            Err(ProjectError::UnsupportedVersion(99)) => {}
            other => panic!("expected UnsupportedVersion, got {other:?}"),
        }
    }

    #[test]
    fn garbage_is_a_parse_error() {
        assert!(matches!(
            from_json("{\"format_version\": 1, \"schematic\": 5}"),
            Err(ProjectError::Parse(_))
        ));
    }
}
