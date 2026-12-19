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

/// The colour theme of the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    /// Follow the operating system (light or dark).
    #[default]
    System,
    Light,
    Dark,
    HighContrast,
}

/// The ways feedback can reach the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Channels {
    /// The agent pulls it with `get_feedback`.
    pub queue: bool,
    /// The user pastes a ready-made prompt.
    pub copy_prompt: bool,
    /// A comment on the pull request (GitHub sources only).
    pub pr_comment: bool,
    /// With the comment, a review that asks for changes.
    pub request_changes: bool,
}

impl Default for Channels {
    fn default() -> Self {
        Self {
            queue: true,
            copy_prompt: true,
            pr_comment: false,
            request_changes: false,
        }
    }
}

impl Channels {
    pub fn any(self) -> bool {
        self.queue || self.copy_prompt || self.pr_comment
    }

    /// Whether every channel of `self` is also in `other`.
    pub fn within(self, other: Self) -> bool {
        (!self.queue || other.queue)
            && (!self.copy_prompt || other.copy_prompt)
            && (!self.pr_comment || other.pr_comment)
            && (!self.request_changes || other.request_changes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Enabled for all repos; a repo can override it (`repos.settings_json`).
    pub feedback_channels: Channels,
    pub when_app_closed: WhenAppClosed,
    pub theme: Theme,
    /// Extra globs of files whose indentation is never hidden as whitespace.
    pub indentation_sensitive: Vec<String>,
    /// Split instead of unified diff view.
    pub split_view: bool,
    /// Font of the code in diffs; empty = the built-in monospace stack.
    pub code_font: String,
    /// Size of the code in px (the UI keeps it between 8 and 32).
    pub code_font_size: u32,
    /// Font ligatures in the code.
    pub code_ligatures: bool,
    /// Archived reviews and backup refs older than this many days are pruned at startup.
    pub retention_days: u32,
    /// An OS notification for every new review.
    pub notifications: bool,
    /// Whether the first-run wizard has been completed (or skipped).
    pub onboarded: bool,
}

pub const DEFAULT_RETENTION_DAYS: u32 = 90;
pub const DEFAULT_CODE_FONT_SIZE: u32 = 12;

impl Default for Settings {
    fn default() -> Self {
        Self {
            feedback_channels: Channels::default(),
            when_app_closed: WhenAppClosed::default(),
            theme: Theme::default(),
            indentation_sensitive: Vec::new(),
            split_view: false,
            code_font: String::new(),
            code_font_size: DEFAULT_CODE_FONT_SIZE,
            code_ligatures: false,
            retention_days: DEFAULT_RETENTION_DAYS,
            notifications: true,
            onboarded: false,
        }
    }
}

impl Settings {
    /// A missing or unreadable file means the defaults: a bad setting must not lose a review.
    pub fn load(data_dir: &Path) -> Self {
        std::fs::read_to_string(data_dir.join(FILE_NAME))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes the file whole (to a temporary file first, so a crash never leaves half of it).
    pub fn save(&self, data_dir: &Path) -> anyhow::Result<()> {
        let temp = data_dir.join(format!("{FILE_NAME}.tmp"));
        std::fs::write(&temp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&temp, data_dir.join(FILE_NAME))?;
        Ok(())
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
    fn enables_every_channel_by_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Settings::load(dir.path()).feedback_channels,
            Channels::default()
        );
    }

    #[test]
    fn saved_settings_load_back_and_missing_fields_keep_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings {
            split_view: true,
            retention_days: 7,
            ..Settings::default()
        };
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), settings);

        std::fs::write(dir.path().join(FILE_NAME), "{}").unwrap();
        let loaded = Settings::load(dir.path());
        assert_eq!(loaded.retention_days, DEFAULT_RETENTION_DAYS);
        assert!(loaded.notifications && !loaded.onboarded);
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
