//! `signiff --smoke-test`: CI starts the real app on a data directory that holds one review.
//! The UI reports back once it has drawn a hunk; the app then exits 0. If that does not happen
//! in time, it exits 1.

use std::time::Duration;

use tauri::AppHandle;

const FLAG: &str = "--smoke-test";
const TIMEOUT: Duration = Duration::from_secs(90);

fn enabled() -> bool {
    std::env::args().any(|arg| arg == FLAG)
}

pub fn start(_app: &AppHandle) {
    if enabled() {
        std::thread::spawn(|| {
            std::thread::sleep(TIMEOUT);
            eprintln!("signiff: smoke test: no review was drawn in {TIMEOUT:?}");
            std::process::exit(1);
        });
    }
}

/// Whether the UI should report that it drew a review.
#[tauri::command]
pub fn smoke_mode() -> bool {
    enabled()
}

#[tauri::command]
pub fn smoke_pass() {
    if !enabled() {
        return;
    }
    println!("smoke test passed");
    std::process::exit(0);
}
