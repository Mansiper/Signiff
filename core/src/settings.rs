//! User settings, stored as `settings.json` in the app-data directory.

use std::path::Path;

use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "settings.json";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhenAppClosed {
    /// Start the app hidden in the tray.
    #[default]
    Launch,
    /// Leave the review for the next manual start.
    Wait,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub when_app_closed: WhenAppClosed,
    /// Extra globs of files whose indentation is never hidden as whitespace.
    pub indentation_sensitive: Vec<String>,
}

impl Settings {
    /// A missing or unreadable file means the defaults: a bad setting must not lose a review.
    pub fn load(data_dir: &Path) -> Self {
        std::fs::read_to_string(data_dir.join(FILE_NAME))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_launches_the_app() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Settings::load(dir.path()).when_app_closed,
            WhenAppClosed::Launch
        );
    }

    #[test]
    fn reads_wait() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE_NAME), r#"{"when_app_closed":"wait"}"#).unwrap();
        assert_eq!(
            Settings::load(dir.path()).when_app_closed,
            WhenAppClosed::Wait
        );
    }
}
