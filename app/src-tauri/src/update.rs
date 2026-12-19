//! Updates through the Tauri updater: signed manifests, checked on demand from the tray.

use anyhow::Result;
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::UpdaterExt;

use crate::commands::Problems;
use crate::tray::message;

/// Registers the updater. It needs `plugins.updater` (public key and endpoints) in the Tauri
/// config, which only release builds have: without it the app has no update menu item, and
/// that is normal, not a problem to report. A real failure goes to the warning icon.
pub fn init(app: &AppHandle) -> bool {
    if !app.config().plugins.0.contains_key("updater") {
        return false;
    }
    match app.plugin(tauri_plugin_updater::Builder::new().build()) {
        Ok(()) => true,
        Err(error) => {
            let text = fill("updates_off", &[("reason", &error.to_string())]);
            Problems::add(app, text);
            false
        }
    }
}

/// Looks for a newer version; installs it and restarts the app when there is one.
pub fn check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Err(error) = run(&app).await {
            eprintln!("signiff: {error:#}");
            let reason = error.to_string();
            tell(&app, &fill("update_failed", &[("reason", &reason)]));
        }
    });
}

async fn run(app: &AppHandle) -> Result<()> {
    match app.updater()?.check().await? {
        None => tell(app, &message("update_none")?),
        Some(update) => {
            tell(
                app,
                &fill("update_installing", &[("version", &update.version)]),
            );
            update.download_and_install(|_, _| {}, || {}).await?;
            app.restart();
        }
    }
    Ok(())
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
            fill("update_installing", &[("version", "1.2.3")]),
            "Installing Signiff 1.2.3; the app restarts."
        );
    }
}
