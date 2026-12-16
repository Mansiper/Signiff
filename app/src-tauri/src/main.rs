// No console window in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod tray;

use anyhow::Result;
use signiff_core::{notify, paths};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};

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

fn listen_for_reviews(app: AppHandle) -> Result<()> {
    let server = notify::Server::bind(&paths::data_dir()?)?;
    std::thread::spawn(move || {
        server.serve(move |_review_id| {
            // The UI reloads on focus too, so a lost event is not fatal.
            let _ = app.emit("reviews-changed", ());
        });
    });
    Ok(())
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
        .invoke_handler(tauri::generate_handler![
            commands::list_reviews,
            commands::mark_opened,
            commands::get_revision,
            commands::set_viewed,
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
        ])
        .setup(|app| {
            tray::create(app.handle())?;
            // Without the socket the app still works; new reviews show up on focus.
            if let Err(error) = listen_for_reviews(app.handle().clone()) {
                eprintln!("signiff: {error:#}");
            }
            if !starts_hidden(std::env::args()) {
                show_main_window(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing keeps the app in the tray; Quit is in the tray menu.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!())
        .expect("cannot start Signiff")
        .run(|_app, _event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                show_main_window(_app);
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
}
