//! Remembers the main window's position, size and maximized/full-screen state in
//! `window.json` in the data directory. Only the normal (restored) geometry is kept, so a
//! maximized window comes back maximized and still un-maximizes to its old size.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use signiff_core::paths;
use tauri::{PhysicalPosition, PhysicalSize, Runtime, WebviewWindow, Window};

const FILE: &str = "window.json";
/// A window must not be smaller than this when restored.
const MIN_SIZE: u32 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub fullscreen: bool,
}

/// The last normal geometry seen while the window was not maximized, full screen or minimized.
#[derive(Default)]
pub struct Tracker(Mutex<Option<State>>);

fn path() -> Option<PathBuf> {
    paths::data_dir().ok().map(|dir| dir.join(FILE))
}

fn read(path: &Path) -> Option<State> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Whether a screen rectangle `(x, y, width, height)` shows at least part of the title bar area.
fn on_screen(state: &State, monitors: &[(i32, i32, u32, u32)]) -> bool {
    monitors.iter().any(|&(mx, my, mw, mh)| {
        let left = state.x.max(mx);
        let top = state.y.max(my);
        let right = (state.x + state.width as i32).min(mx + mw as i32);
        let bottom = (state.y + state.height as i32).min(my + mh as i32);
        right - left >= 100 && bottom - top >= 50
    })
}

/// Applies the saved state before the window is shown. A position that no monitor shows any
/// more (a disconnected screen) is dropped and the window is centred instead.
pub fn restore<R: Runtime>(window: &WebviewWindow<R>) {
    let Some(state) = path().and_then(|p| read(&p)) else {
        return;
    };
    if state.width < MIN_SIZE || state.height < MIN_SIZE {
        return;
    }
    let _ = window.set_size(PhysicalSize::new(state.width, state.height));
    let monitors: Vec<_> = window
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| {
            (
                m.position().x,
                m.position().y,
                m.size().width,
                m.size().height,
            )
        })
        .collect();
    if on_screen(&state, &monitors) {
        let _ = window.set_position(PhysicalPosition::new(state.x, state.y));
    } else {
        let _ = window.center();
    }
    if state.fullscreen {
        let _ = window.set_fullscreen(true);
    } else if state.maximized {
        let _ = window.maximize();
    }
}

/// Call on every move/resize: keeps the geometry of a normal window.
pub fn track<R: Runtime>(window: &Window<R>, tracker: &Tracker) {
    if window.is_maximized().unwrap_or(true)
        || window.is_fullscreen().unwrap_or(true)
        || window.is_minimized().unwrap_or(true)
    {
        return;
    }
    let (Ok(position), Ok(size)) = (window.outer_position(), window.inner_size()) else {
        return;
    };
    if size.width < MIN_SIZE || size.height < MIN_SIZE {
        return;
    }
    *tracker.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(State {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
        maximized: false,
        fullscreen: false,
    });
}

/// Writes the state; failing to write it is not worth bothering the user.
pub fn save<R: Runtime>(window: &Window<R>, tracker: &Tracker) {
    track(window, tracker);
    let Some(mut state) = *tracker.0.lock().unwrap_or_else(|e| e.into_inner()) else {
        return;
    };
    state.maximized = window.is_maximized().unwrap_or(false);
    state.fullscreen = window.is_fullscreen().unwrap_or(false);
    if let (Some(path), Ok(json)) = (path(), serde_json::to_string(&state)) {
        let _ = std::fs::write(path, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: i32, y: i32) -> State {
        State {
            x,
            y,
            width: 1100,
            height: 750,
            maximized: false,
            fullscreen: false,
        }
    }

    #[test]
    fn a_window_on_a_monitor_is_kept() {
        assert!(on_screen(&at(100, 100), &[(0, 0, 1920, 1080)]));
        assert!(on_screen(
            &at(-1900, 100),
            &[(-1920, 0, 1920, 1080), (0, 0, 1920, 1080)]
        ));
    }

    #[test]
    fn a_window_on_a_missing_monitor_is_not() {
        assert!(!on_screen(&at(2500, 100), &[(0, 0, 1920, 1080)]));
        assert!(!on_screen(&at(-32000, -32000), &[(0, 0, 1920, 1080)]));
        assert!(!on_screen(&at(0, 0), &[]));
    }

    #[test]
    fn old_files_without_the_flags_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        std::fs::write(&file, r#"{"x":1,"y":2,"width":800,"height":600}"#).unwrap();
        let state = read(&file).unwrap();
        assert!(!state.maximized && !state.fullscreen);
        assert_eq!(state.width, 800);
    }
}
