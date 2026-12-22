// No console window in release builds on Windows.
// Also in debug builds: a console window next to the app is never wanted.
#![windows_subsystem = "windows"]

mod commands;
mod smoke;
mod tray;
mod update;
mod window_state;

use anyhow::Result;
use signiff_core::settings::Settings;
use signiff_core::{db, notify, onboarding, paths, retention, reviews};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_notification::{ActionPerformed, NotificationExt};

/// Set by `signiff-mcp` when it starts the app for a new review.
const HIDDEN_FLAG: &str = "--hidden";

fn starts_hidden(args: impl IntoIterator<Item = impl AsRef<str>>) -> bool {
    args.into_iter().any(|arg| arg.as_ref() == HIDDEN_FLAG)
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        // Failing to raise the window is not worth stopping the app.
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// The key under which a review's notification carries its id.
const REVIEW_KEY: &str = "review";

/// The review a clicked notification was about; other notifications (updates) have none.
fn review_of(performed: &ActionPerformed) -> Option<i64> {
    performed.notification()?.extra().get(REVIEW_KEY)?.as_i64()
}

/// A click on any of the app's notifications opens the main window, on the review it is about.
/// The plugin reports only clicks on notifications shown after a handler exists, so this runs
/// before the first one.
fn open_on_notification_click(app: &AppHandle) -> Result<()> {
    let handle = app.clone();
    app.notification().on_action(move |performed| {
        show_main_window(&handle);
        if let Some(id) = review_of(performed) {
            // The window is up either way; a lost event only leaves the tab unchanged.
            let _ = handle.emit("open-review", id);
        }
    })?;
    Ok(())
}

fn listen_for_reviews(app: AppHandle) -> Result<()> {
    let server = notify::Server::bind(&paths::data_dir()?)?;
    std::thread::spawn(move || {
        server.serve(move |review_id| {
            // The UI reloads on focus too, so a lost event is not fatal.
            let _ = app.emit("reviews-changed", ());
            if let Err(error) = announce(&app, review_id) {
                eprintln!("signiff: {error:#}");
            }
        });
    });
    Ok(())
}

/// Updates the tray badge, and tells the user about a review they have not seen yet.
fn announce(app: &AppHandle, review_id: i64) -> Result<()> {
    let dir = paths::data_dir()?;
    let conn = db::open(&dir)?;
    let list = reviews::list(&conn)?;
    tray::set_unread(app, list.iter().filter(|r| r.state == "unread").count());
    let new = list
        .iter()
        .find(|r| r.id == review_id && r.state == "unread");
    if let Some(review) = new
        && Settings::load(&dir).notifications
    {
        app.notification()
            .builder()
            .title(tray::message("notification_title")?)
            .body(&review.title)
            .extra(REVIEW_KEY, review.id)
            .show()?;
    }
    Ok(())
}

/// Prunes old archived reviews and backups, then sets the badge for what is waiting.
fn start_up(app: &AppHandle) -> Result<()> {
    let dir = paths::data_dir()?;
    let conn = db::open(&dir)?;
    retention::prune(&conn, Settings::load(&dir).retention_days)?;
    let unread = reviews::list(&conn)?
        .iter()
        .filter(|r| r.state == "unread")
        .count();
    tray::set_unread(app, unread);
    onboarding::remember_appimage(&dir)?;
    Ok(())
}

#[tauri::command]
fn autostart_enabled(app: AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> Result<(), String> {
    let launch = app.autolaunch();
    // Disabling an entry that does not exist is an error on some platforms.
    if launch.is_enabled().ok() == Some(enabled) {
        return Ok(());
    }
    let result = if enabled {
        launch.enable()
    } else {
        launch.disable()
    };
    result.map_err(|e| e.to_string())
}

/// Deletes a review from the database (and its refs); the tray badge follows.
#[tauri::command(async)]
fn delete_review(app: AppHandle, review_id: i64) -> Result<(), String> {
    let run = || -> Result<()> {
        let conn = db::open(&paths::data_dir()?)?;
        retention::delete_review(&conn, review_id)?;
        let unread = reviews::list(&conn)?
            .iter()
            .filter(|r| r.state == "unread")
            .count();
        tray::set_unread(&app, unread);
        Ok(())
    };
    run().map_err(|e| format!("{e:#}"))
}

fn main() {
    tauri::Builder::default()
        // Must be the first plugin: a second launch only raises the running app.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if !starts_hidden(&args) {
                show_main_window(app);
            }
        }))
        // The UI may open task links; `capabilities` limits it to web addresses.
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        // Started with `--hidden`, so that a login start goes to the tray.
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![HIDDEN_FLAG]),
        ))
        .invoke_handler(tauri::generate_handler![
            commands::list_reviews,
            commands::mark_opened,
            commands::get_revision,
            commands::set_viewed,
            commands::file_lines,
            commands::new_version,
            commands::get_changes,
            commands::action_bar,
            commands::run_action,
            commands::pr_status,
            commands::run_pr_action,
            commands::undo_action,
            commands::load_revision,
            commands::set_comment,
            commands::feedback_draft,
            commands::feedback_preview,
            commands::send_feedback,
            commands::feedback_history,
            commands::get_settings,
            commands::save_settings,
            commands::onboarding,
            commands::plan_snippet,
            commands::apply_snippet,
            commands::mcp_clock,
            commands::mcp_seen,
            commands::store_github_token,
            commands::register_clone,
            commands::search_reviews,
            commands::app_problems,
            commands::update_status,
            commands::check_updates,
            smoke::smoke_mode,
            smoke::smoke_pass,
            set_autostart,
            delete_review,
            autostart_enabled,
        ])
        .setup(|app| {
            app.manage(commands::Problems::default());
            let updates = update::init(app.handle());
            tray::create(app.handle(), updates)?;
            smoke::start(app.handle());
            app.manage(window_state::Tracker::default());
            if let Some(window) = app.get_webview_window("main") {
                window_state::restore(&window);
            }
            if let Err(error) = start_up(app.handle()) {
                eprintln!("signiff: {error:#}");
                commands::Problems::add(app.handle(), format!("{error:#}"));
            }
            if let Err(error) = open_on_notification_click(app.handle()) {
                eprintln!("signiff: {error:#}");
                commands::Problems::add(app.handle(), format!("{error:#}"));
            }
            // Without the socket the app still works; new reviews show up on focus.
            if let Err(error) = listen_for_reviews(app.handle().clone()) {
                eprintln!("signiff: {error:#}");
                commands::Problems::add(app.handle(), format!("{error:#}"));
            }
            if !starts_hidden(std::env::args()) {
                show_main_window(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            let tracker = window.state::<window_state::Tracker>();
            match event {
                WindowEvent::Moved(_) | WindowEvent::Resized(_) if window.label() == "main" => {
                    window_state::track(window, &tracker);
                }
                // Closing keeps the app in the tray; Quit is in the tray menu.
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    if window.label() == "main" {
                        window_state::save(window, &tracker);
                    }
                    let _ = window.hide();
                }
                _ => {}
            }
        })
        .build(tauri::generate_context!())
        .expect("cannot start Signiff")
        .run(|app, event| {
            // Quit from the tray: the window is still there, so its state can be saved.
            if let tauri::RunEvent::ExitRequested { .. } = event
                && let Some(window) = app.get_webview_window("main")
            {
                window_state::save(
                    &window.as_ref().window(),
                    &app.state::<window_state::Tracker>(),
                );
            }
            if let tauri::RunEvent::ExitRequested { .. } = event {
                update::install_on_quit(app);
            }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                show_main_window(app);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_only_with_the_flag() {
        assert!(starts_hidden(["signiff", "--hidden"]));
        assert!(!starts_hidden(["signiff"]));
    }

    fn clicked(extra: serde_json::Value) -> ActionPerformed {
        serde_json::from_value(serde_json::json!({
            "actionId": "tap",
            "inputValue": null,
            "notification": { "id": 1, "title": "New review", "extra": extra },
        }))
        .unwrap()
    }

    #[test]
    fn a_click_names_the_review_only_when_the_notification_has_one() {
        let about_seven = clicked(serde_json::json!({ REVIEW_KEY: 7 }));
        assert_eq!(review_of(&about_seven), Some(7));
        assert_eq!(review_of(&clicked(serde_json::json!({}))), None);
    }
}
