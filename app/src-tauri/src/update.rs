//! Updates through the Tauri updater: signed manifests, checked at start, every 24 hours and on
//! demand. A found update is downloaded in the background and installed when the app quits.

use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Result, bail};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::commands::Problems;
use crate::tray::message;

const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const FIRST_CHECK: Duration = Duration::from_secs(15);

/// The update that was found, and its installer once downloaded.
#[derive(Default)]
pub struct Pending(Mutex<Found>);

#[derive(Default)]
struct Found {
    update: Option<Update>,
    bytes: Option<Vec<u8>>,
    busy: bool,
}

/// What the UI shows: whether updates exist in this build, and the version waiting.
#[derive(Serialize)]
pub struct Status {
    enabled: bool,
    version: Option<String>,
}

fn enabled(app: &AppHandle) -> bool {
    app.config().plugins.0.contains_key("updater")
}

/// Registers the updater. It needs `plugins.updater` (public key and endpoints) in the Tauri
/// config, which only release builds have: without it the app has no update menu item, and
/// that is normal, not a problem to report. A real failure goes to the warning icon.
pub fn init(app: &AppHandle) -> bool {
    app.manage(Pending::default());
    if !enabled(app) {
        return false;
    }
    match app.plugin(tauri_plugin_updater::Builder::new().build()) {
        Ok(()) => {
            watch(app.clone());
            true
        }
        Err(error) => {
            let text = fill("updates_off", &[("reason", &error.to_string())]);
            Problems::add(app, text);
            false
        }
    }
}

/// Quiet background checks: a failure (offline, no release yet) is not worth a message.
fn watch(app: AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(FIRST_CHECK);
        loop {
            if let Err(error) = tauri::async_runtime::block_on(look(&app)) {
                eprintln!("signiff: update check: {error:#}");
            }
            std::thread::sleep(EVERY);
        }
    });
}

pub fn status(app: &AppHandle) -> Status {
    let version = app.state::<Pending>().0.lock().ok().and_then(|found| {
        found.bytes.as_ref()?;
        found.update.as_ref().map(|update| update.version.clone())
    });
    Status {
        enabled: enabled(app),
        version,
    }
}

/// Looks for a newer version. A new one is remembered, announced to the UI (`update-available`)
/// and downloaded in the background. Returns its version.
pub async fn look(app: &AppHandle) -> Result<Option<String>> {
    if !enabled(app) {
        bail!("updates are not available in this build");
    }
    let Some(update) = app.updater()?.check().await? else {
        return Ok(None);
    };
    let version = update.version.clone();
    let pending = app.state::<Pending>();
    {
        let mut found = pending
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("update state is broken"))?;
        let same = found
            .update
            .as_ref()
            .is_some_and(|known| known.version == version);
        if same && (found.bytes.is_some() || found.busy) {
            return Ok(Some(version));
        }
        if !same {
            *found = Found::default();
        }
        found.update = Some(update.clone());
        found.busy = true;
    }
    let downloaded = update.download(|_, _| {}, || {}).await;
    let mut found = pending
        .0
        .lock()
        .map_err(|_| anyhow::anyhow!("update state is broken"))?;
    found.busy = false;
    // A failed download leaves no bytes, so the next check tries again.
    let bytes = downloaded?;
    if found
        .update
        .as_ref()
        .is_some_and(|known| known.version == version)
    {
        found.bytes = Some(bytes);
        drop(found);
        let _ = app.emit("update-available", &version);
    }
    Ok(Some(version))
}

/// Installs the downloaded update. Called when the app quits; on Windows the installer takes
/// over and this process ends here. Nothing happens when no update is ready.
pub fn install_on_quit(app: &AppHandle) {
    let ready = app.state::<Pending>().0.lock().ok().and_then(|mut found| {
        let bytes = found.bytes.take()?;
        Some((found.update.take()?, bytes))
    });
    if let Some((update, bytes)) = ready
        && let Err(error) = update.install(bytes)
    {
        eprintln!("signiff: update install: {error:#}");
    }
}

/// The tray item: checks now and says what it found.
pub fn check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        match look(&app).await {
            Ok(None) => tell(&app, &message("update_none").unwrap_or_default()),
            Ok(Some(version)) => tell(&app, &fill("update_found", &[("version", &version)])),
            Err(error) => {
                eprintln!("signiff: {error:#}");
                let reason = error.to_string();
                tell(&app, &fill("update_failed", &[("reason", &reason)]));
            }
        }
    });
}

fn tell(app: &AppHandle, text: &str) {
    let title = message("app_name").unwrap_or_default();
    // A failing notification must not hide the update itself.
    let _ = app.notification().builder().title(title).body(text).show();
}

/// A catalog message with `{name}` placeholders filled in.
fn fill(key: &str, values: &[(&str, &str)]) -> String {
    let mut text = message(key).unwrap_or_default();
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_placeholders() {
        assert_eq!(
            fill("update_found", &[("version", "1.2.3")]),
            "Signiff 1.2.3 is ready; it installs when you quit."
        );
    }
}
