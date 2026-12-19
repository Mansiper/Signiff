//! Tray icon and its menu. Labels come from the same catalog as the UI.

use anyhow::{Context, Result};
use tauri::AppHandle;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

use crate::show_main_window;

const MESSAGES: &str = include_str!("../../messages/en.json");

pub fn message(key: &str) -> Result<String> {
    let messages: serde_json::Value = serde_json::from_str(MESSAGES)?;
    let text = messages[key].as_str();
    Ok(text
        .with_context(|| format!("no message {key:?}"))?
        .to_owned())
}

const ID: &str = "main";

/// The tray shows how many reviews are unread: in the tooltip everywhere, and next to the icon
/// where the OS has room for text (macOS).
pub fn set_unread(app: &AppHandle, unread: usize) {
    let Some(tray) = app.tray_by_id(ID) else {
        return;
    };
    let name = message("app_name").unwrap_or_default();
    let tooltip = match unread {
        0 => name,
        n => format!("{name} ({n})"),
    };
    // A failing tray must not break the app.
    let _ = tray.set_tooltip(Some(tooltip));
    let _ = tray.set_title((unread > 0).then(|| unread.to_string()));
}

/// `updates`: the updater is configured, so the menu offers it.
pub fn create(app: &AppHandle, updates: bool) -> Result<()> {
    let open = MenuItem::with_id(app, "open", message("tray_open")?, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", message("tray_quit")?, true, None::<&str>)?;
    let update = MenuItem::with_id(app, "update", message("tray_update")?, true, None::<&str>)?;
    let menu = if updates {
        Menu::with_items(app, &[&open, &update, &quit])?
    } else {
        Menu::with_items(app, &[&open, &quit])?
    };

    TrayIconBuilder::with_id(ID)
        .icon(app.default_window_icon().context("no app icon")?.clone())
        .tooltip(message("app_name")?)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main_window(app),
            "update" => crate::update::check(app.clone()),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_labels_are_in_the_catalog() {
        for key in [
            "app_name",
            "tray_open",
            "tray_quit",
            "tray_update",
            "update_none",
            "notification_title",
        ] {
            assert!(!message(key).unwrap().is_empty());
        }
    }
}
