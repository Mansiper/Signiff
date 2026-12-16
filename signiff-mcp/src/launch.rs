//! Starting the desktop app hidden in the tray.

use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use signiff_core::{onboarding, paths};

/// The app is installed next to `signiff-mcp` (Tauri sidecar layout, and `target/<profile>`);
/// an AppImage leaves a copy of this binary in the data directory and remembers its own path.
pub fn launch_app() -> Result<()> {
    let exe = std::env::current_exe()?;
    let app = onboarding::app_to_launch(&paths::data_dir()?, &exe)
        .with_context(|| format!("no Signiff app found for {}", exe.display()))?;

    let mut command = Command::new(&app);
    command
        .arg("--hidden")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach(&mut command);
    command
        .spawn()
        .with_context(|| format!("cannot start {}", app.display()))?;
    Ok(())
}

#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};

    // Windows children inherit every inheritable handle. Without this the app would keep the
    // MCP client's pipes open for as long as it runs.
    for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: plain Win32 calls on this process's own standard handles.
        unsafe { SetHandleInformation(GetStdHandle(id), HANDLE_FLAG_INHERIT, 0) };
    }
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(unix)]
fn detach(command: &mut Command) {
    // Own process group: stopping the agent session must not stop the app.
    std::os::unix::process::CommandExt::process_group(command, 0);
}
