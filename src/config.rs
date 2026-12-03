//! Persistent lightweight application settings.

use std::{fs, path::PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum QualityPreset {
    /// AAC / MP3 up to 320 kbps: smallest memory footprint & fastest buffering while gaming.
    #[default]
    Balanced,
    /// FLAC / Lossless where available (uses slightly more RAM per buffered track).
    Lossless,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub volume: f32,
    pub quality: QualityPreset,
    pub minimize_to_tray: bool,
    pub gaming_priority: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            volume: 0.8,
            quality: QualityPreset::Balanced,
            minimize_to_tray: true,
            gaming_priority: true,
        }
    }
}

impl AppConfig {
    fn config_path() -> Option<PathBuf> {
        let dirs = ProjectDirs::from("dev", "ym-lite", "ym-lite")?;
        Some(dirs.config_dir().join("settings.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, QualityPreset};

    #[test]
    fn config_roundtrip_defaults() {
        let cfg = AppConfig {
            volume: 0.42,
            quality: QualityPreset::Lossless,
            minimize_to_tray: false,
            gaming_priority: true,
        };
        let raw = serde_json::to_string(&cfg).unwrap();
        let parsed: AppConfig = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.quality, QualityPreset::Lossless);
        assert!(!parsed.minimize_to_tray);
        assert!(parsed.gaming_priority);
        assert!((parsed.volume - 0.42).abs() < 1e-6);
    }
}
