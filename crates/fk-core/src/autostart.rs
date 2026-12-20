//! Start-at-login registration via `HKCU\...\Run` (no admin needed).

use anyhow::Result;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Register `command` to run at login under `name`.
pub fn enable(name: &str, command: &str) -> Result<()> {
    imp::set(name, Some(command))
}

pub fn disable(name: &str) -> Result<()> {
    imp::set(name, None)
}

/// The registered command, if any.
pub fn get(name: &str) -> Option<String> {
    imp::get(name)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::win::{from_wide, wide};
    use anyhow::bail;
    use windows_sys::Win32::System::Registry::*;

    pub fn set(name: &str, command: Option<&str>) -> Result<()> {
        let key_path = wide(RUN_KEY);
        let mut key: HKEY = std::ptr::null_mut();
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                key_path.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut key,
                std::ptr::null_mut(),
            )
        };
        if rc != 0 {
            bail!("open Run key failed ({rc})");
        }
        let vname = wide(name);
        let rc = unsafe {
            match command {
                Some(cmd) => {
                    let data = wide(cmd);
                    RegSetValueExW(key, vname.as_ptr(), 0, REG_SZ, data.as_ptr() as *const u8, (data.len() * 2) as u32)
                }
                None => {
                    let r = RegDeleteValueW(key, vname.as_ptr());
                    if r == 2 { 0 } else { r } // ERROR_FILE_NOT_FOUND is fine
                }
            }
        };
        unsafe { RegCloseKey(key) };
        if rc != 0 {
            bail!("update Run key failed ({rc})");
        }
        Ok(())
    }

    pub fn get(name: &str) -> Option<String> {
        let key_path = wide(RUN_KEY);
        let vname = wide(name);
        let mut buf = vec![0u16; 2048];
        let mut size = (buf.len() * 2) as u32;
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key_path.as_ptr(),
                vname.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut _,
                &mut size,
            )
        };
        (rc == 0).then(|| from_wide(&buf))
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn set(_name: &str, _command: Option<&str>) -> Result<()> {
        Ok(())
    }
    pub fn get(_name: &str) -> Option<String> {
        None
    }
}
