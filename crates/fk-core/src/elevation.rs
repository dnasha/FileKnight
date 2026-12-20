//! Administrator rights: detect them and relaunch with them (UAC prompt).

use anyhow::Result;
use std::path::Path;

/// Is this process running elevated (as administrator)?
pub fn is_elevated() -> bool {
    imp::is_elevated()
}

/// Start `exe` with `params` elevated. Windows shows the UAC prompt; returns
/// an error if the user declines.
pub fn run_elevated(exe: &Path, params: &str) -> Result<()> {
    imp::shell_execute("runas", &exe.display().to_string(), params)
}

/// Open a file, folder, URL or `ms-settings:` page with its default handler.
pub fn shell_open(target: &str) -> Result<()> {
    imp::shell_execute("open", target, "")
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::win::wide;
    use anyhow::bail;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_sys::Win32::UI::Shell::ShellExecuteW;

    pub fn is_elevated() -> bool {
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut len = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                &mut e as *mut _ as *mut _,
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            );
            CloseHandle(token);
            ok != 0 && e.TokenIsElevated != 0
        }
    }

    pub fn shell_execute(verb: &str, file: &str, params: &str) -> Result<()> {
        let (v, f, p) = (wide(verb), wide(file), wide(params));
        let h = unsafe {
            ShellExecuteW(std::ptr::null_mut(), v.as_ptr(), f.as_ptr(), p.as_ptr(), std::ptr::null(), 1 /* SW_SHOWNORMAL */)
        };
        // Per the docs, values <= 32 are errors (5 = access denied / UAC declined).
        let code = h as isize;
        if code <= 32 {
            bail!(if code == 5 { "Administrator rights were declined".to_string() } else { format!("Couldn't start {file} (code {code})") });
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn is_elevated() -> bool {
        false
    }
    pub fn shell_execute(_verb: &str, _file: &str, _params: &str) -> Result<()> {
        anyhow::bail!("not supported on this platform")
    }
}
