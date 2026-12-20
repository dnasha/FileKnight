//! Send files to the Windows Recycle Bin instead of deleting them outright.

use anyhow::{bail, Result};
use std::path::Path;

/// Move the given files/folders to the Recycle Bin (silently, no dialogs).
pub fn move_to_recycle_bin(paths: &[&Path]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    imp::recycle(paths)
}

/// Total bytes and item count in the Recycle Bins of all drives.
pub fn bin_info() -> Option<(u64, u64)> {
    imp::bin_info()
}

/// Permanently empty the Recycle Bins of all drives (no dialogs).
pub fn empty_bin() -> Result<()> {
    imp::empty_bin()
}

#[cfg(windows)]
mod imp {
    use super::*;

    pub fn bin_info() -> Option<(u64, u64)> {
        let mut info = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, i64Size: 0, i64NumItems: 0 };
        let hr = unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) };
        (hr >= 0).then_some((info.i64Size.max(0) as u64, info.i64NumItems.max(0) as u64))
    }

    pub fn empty_bin() -> Result<()> {
        let flags = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND;
        let hr = unsafe { SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), flags) };
        // E_UNEXPECTED (0x8000FFFF) is returned when the bin is already empty.
        if hr < 0 && hr as u32 != 0x8000_FFFF {
            bail!("Emptying the Recycle Bin failed ({:#x})", hr as u32);
        }
        Ok(())
    }
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::*;

    pub fn recycle(paths: &[&Path]) -> Result<()> {
        // pFrom is a double-NUL-terminated list of NUL-separated absolute paths.
        let mut from: Vec<u16> = Vec::new();
        for p in paths {
            let abs = std::path::absolute(p)?;
            from.extend(abs.as_os_str().encode_wide());
            from.push(0);
        }
        from.push(0);
        let mut op = SHFILEOPSTRUCTW {
            hwnd: std::ptr::null_mut(),
            wFunc: FO_DELETE,
            pFrom: from.as_ptr(),
            pTo: std::ptr::null(),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16,
            fAnyOperationsAborted: 0,
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: std::ptr::null(),
        };
        let rc = unsafe { SHFileOperationW(&mut op) };
        if rc != 0 {
            bail!("Recycle Bin operation failed (code {rc:#x})");
        }
        if op.fAnyOperationsAborted != 0 {
            bail!("Recycle Bin operation was aborted");
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn bin_info() -> Option<(u64, u64)> {
        None
    }
    pub fn empty_bin() -> Result<()> {
        bail!("Recycle Bin is only supported on Windows")
    }
    pub fn recycle(_paths: &[&Path]) -> Result<()> {
        bail!("Recycle Bin is only supported on Windows")
    }
}
