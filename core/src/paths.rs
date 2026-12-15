//! The app-data directory shared by the app and every `signiff-mcp` process.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Overrides the app-data directory (tests, side-by-side installs).
pub const DATA_DIR_ENV: &str = "SIGNIFF_DATA_DIR";

/// Returns the app-data directory, creating it with user-only permissions.
pub fn data_dir() -> Result<PathBuf> {
    let dir = match std::env::var_os(DATA_DIR_ENV).filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => dirs::data_dir()
            .context("no app-data directory on this system")?
            .join("signiff"),
    };
    create_private_dir(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    Ok(dir)
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
