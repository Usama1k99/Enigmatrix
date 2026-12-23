//! The few things that differ between operating systems.

use std::path::Path;
use std::process::Command;

pub fn is_admin() -> bool {
    #[cfg(windows)]
    // SAFETY: takes no arguments and only queries the process token.
    return unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 };
    #[cfg(unix)]
    // SAFETY: always succeeds and has no side effects.
    return unsafe { libc::geteuid() == 0 };
}

/// Whether the system asks programs to animate.
pub fn animations_enabled() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
        let mut on: i32 = 1;
        // SAFETY: this query writes one BOOL to the pointer, which outlives the call.
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
        on != 0
    }
    #[cfg(not(windows))]
    true
}

/// Start another copy with admin rights. The caller then closes this one.
pub fn restart_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOW};
        let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
        let (verb, file) = (wide("runas".as_ref()), wide(exe.as_os_str()));
        // SAFETY: both strings are NUL-terminated and outlive the call; the rest may be null.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOW,
            )
        };
        if result as isize > 32 { Ok(()) } else { Err("Couldn't restart with admin rights.".into()) }
    }
    #[cfg(unix)]
    {
        use std::io::IsTerminal;
        if !std::io::stdin().is_terminal() {
            return Err(format!("There's no terminal to ask for a password in. Run: sudo {}", exe.display()));
        }
        Command::new("sudo").arg(exe).spawn().map(drop).map_err(|e| e.to_string())
    }
}

pub fn open_folder(path: &Path) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = Command::new(program).arg(path).spawn();
}

/// Group the window under its own taskbar entry.
pub fn set_app_id() {
    #[cfg(windows)]
    {
        let id: Vec<u16> = "Enigmatrix.App\0".encode_utf16().collect();
        // SAFETY: the string is NUL-terminated and outlives the call.
        unsafe { windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(id.as_ptr()) };
    }
}
