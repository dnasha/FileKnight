//! Spawning detached helper processes (the background Hydra guardian).

use anyhow::Result;
use std::path::Path;
use std::process::Command;

/// Launch `exe args...` fully detached: no console window, survives our exit.
pub fn spawn_detached(exe: &Path, args: &[&str]) -> Result<()> {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.spawn()?;
    Ok(())
}

/// Lower-cased executable names of all running processes (e.g. `chrome.exe`).
pub fn running_process_names() -> std::collections::HashSet<String> {
    imp::names()
}

#[cfg(windows)]
mod imp {
    use crate::win::from_wide;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;

    pub fn names() -> std::collections::HashSet<String> {
        let mut out = std::collections::HashSet::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return out;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e);
            while ok != 0 {
                out.insert(from_wide(&e.szExeFile).to_lowercase());
                ok = Process32NextW(snap, &mut e);
            }
            CloseHandle(snap);
        }
        out
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn names() -> std::collections::HashSet<String> {
        Default::default()
    }
}
