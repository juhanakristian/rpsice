//! App settings, persisted to the platform config directory.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

const CONFIG_FILE: &str = "settings.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// ngspice executable name or absolute path.
    #[serde(default = "default_ngspice_path")]
    pub ngspice_path: String,
}

fn default_ngspice_path() -> String {
    "ngspice".to_string()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ngspice_path: default_ngspice_path(),
        }
    }
}

impl Settings {
    /// Load from the platform config path; defaults when absent or invalid.
    pub fn load() -> Self {
        Self::load_from(&config_path()).unwrap_or_default()
    }

    /// Load from an explicit path, `None` if it cannot be read or parsed.
    pub fn load_from(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Save to the platform config path, creating directories as needed.
    pub fn save(&self) -> anyhow::Result<()> {
        self.save_to(&config_path())
    }

    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self).expect("settings serialize");
        std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
    }
}

/// Full path of the settings file: `<config dir>/rspice/settings.json`.
pub fn config_path() -> PathBuf {
    config_dir().join("rspice").join(CONFIG_FILE)
}

fn config_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library/Application Support");
        }
    } else if cfg!(target_os = "windows") {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata);
        }
    } else {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg);
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".config");
        }
    }
    PathBuf::from(".config")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_ngspice_on_path() {
        assert_eq!(Settings::default().ngspice_path, "ngspice");
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join(CONFIG_FILE);
        let settings = Settings {
            ngspice_path: "/opt/homebrew/bin/ngspice".to_string(),
        };
        settings.save_to(&path).expect("save");
        assert_eq!(Settings::load_from(&path), Some(settings));
    }

    #[test]
    fn missing_or_corrupt_file_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load_from(&dir.path().join("nope.json")), None);
        let bad = dir.path().join("bad.json");
        std::fs::write(&bad, "not json").unwrap();
        assert_eq!(Settings::load_from(&bad), None);
    }

    #[test]
    fn empty_object_uses_default_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        std::fs::write(&path, "{}").unwrap();
        assert_eq!(Settings::load_from(&path).unwrap().ngspice_path, "ngspice");
    }

    #[test]
    fn config_path_ends_with_rspice_settings_json() {
        let path = config_path();
        assert!(path.ends_with("rspice/settings.json"), "{}", path.display());
    }
}
