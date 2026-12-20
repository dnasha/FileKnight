//! Volume discovery, used to place replicas on *different physical disks*.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VolumeKind {
    Fixed,
    Removable,
    Network,
    Other,
}

#[derive(Debug, Clone)]
pub struct Volume {
    /// e.g. `D:\`
    pub root: PathBuf,
    pub label: String,
    pub kind: VolumeKind,
    pub total: u64,
    pub free: u64,
    /// Physical disk number (`\\.\PhysicalDriveN`) when it can be queried.
    pub physical_disk: Option<u32>,
}

impl Volume {
    pub fn display_name(&self) -> String {
        let root = self.root.display().to_string();
        let root = root.trim_end_matches('\\');
        if self.label.is_empty() {
            root.to_string()
        } else {
            format!("{} ({root})", self.label)
        }
    }
}

/// Free/total bytes for the volume containing `p` (walks up to an existing ancestor).
pub fn space_for(p: &Path) -> Option<(u64, u64)> {
    let mut cur = Some(p);
    while let Some(c) = cur {
        if c.exists() {
            return imp::space(c);
        }
        cur = c.parent();
    }
    None
}

/// The mount root (`C:\`) of the volume that contains `p`.
pub fn volume_root(p: &Path) -> Option<PathBuf> {
    imp::volume_root(p)
}

/// Physical disk number backing the volume of `p`.
pub fn physical_disk_of(p: &Path) -> Option<u32> {
    imp::physical_disk(&volume_root(p)?)
}

/// `Some(true)` if both paths live on the same physical disk, `None` if unknown.
pub fn same_physical_disk(a: &Path, b: &Path) -> Option<bool> {
    let (ra, rb) = (volume_root(a)?, volume_root(b)?);
    if crate::fsutil::normalize(&ra) == crate::fsutil::normalize(&rb) {
        return Some(true);
    }
    Some(imp::physical_disk(&ra)? == imp::physical_disk(&rb)?)
}

pub fn list_volumes() -> Vec<Volume> {
    imp::list()
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::win::{from_wide, wide};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{IOCTL_STORAGE_GET_DEVICE_NUMBER, STORAGE_DEVICE_NUMBER};

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;

    pub fn space(p: &Path) -> Option<(u64, u64)> {
        let w = wide(p);
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) };
        (ok != 0).then_some((avail, total))
    }

    pub fn volume_root(p: &Path) -> Option<PathBuf> {
        // GetVolumePathNameW needs an existing-ish path; walk up if necessary.
        let mut cur = Some(p);
        while let Some(c) = cur {
            if c.exists() {
                let w = wide(c);
                let mut buf = [0u16; 1024];
                let ok = unsafe { GetVolumePathNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
                if ok != 0 {
                    return Some(PathBuf::from(from_wide(&buf)));
                }
            }
            cur = c.parent();
        }
        None
    }

    pub fn physical_disk(root: &Path) -> Option<u32> {
        let s = root.display().to_string();
        let letter = s.trim_end_matches('\\');
        if !(letter.len() == 2 && letter.ends_with(':')) {
            return None; // mounted folders / UNC: unknown
        }
        let dev = wide(format!(r"\\.\{letter}"));
        unsafe {
            let h = CreateFileW(
                dev.as_ptr(),
                0, // no access needed for this IOCTL, so no admin
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut out = STORAGE_DEVICE_NUMBER::default();
            let mut ret = 0u32;
            let ok = DeviceIoControl(
                h,
                IOCTL_STORAGE_GET_DEVICE_NUMBER,
                std::ptr::null(),
                0,
                &mut out as *mut _ as *mut _,
                std::mem::size_of::<STORAGE_DEVICE_NUMBER>() as u32,
                &mut ret,
                std::ptr::null_mut(),
            );
            CloseHandle(h);
            (ok != 0).then_some(out.DeviceNumber)
        }
    }

    pub fn list() -> Vec<Volume> {
        let mask = unsafe { GetLogicalDrives() };
        let mut out = Vec::new();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            let root = PathBuf::from(format!("{letter}:\\"));
            let w = wide(&root);
            let kind = match unsafe { GetDriveTypeW(w.as_ptr()) } {
                DRIVE_FIXED => VolumeKind::Fixed,
                DRIVE_REMOVABLE => VolumeKind::Removable,
                DRIVE_REMOTE => VolumeKind::Network,
                _ => VolumeKind::Other,
            };
            if kind == VolumeKind::Other {
                continue; // CD-ROM, RAM disk, unknown
            }
            let Some((free, total)) = space(&root) else { continue }; // not ready (empty card reader)
            let mut label = [0u16; 261];
            unsafe {
                GetVolumeInformationW(
                    w.as_ptr(),
                    label.as_mut_ptr(),
                    label.len() as u32,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                );
            }
            let physical_disk = if kind == VolumeKind::Network { None } else { physical_disk(&root) };
            out.push(Volume { root, label: from_wide(&label), kind, total, free, physical_disk });
        }
        out
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn space(_p: &Path) -> Option<(u64, u64)> {
        None
    }
    pub fn volume_root(_p: &Path) -> Option<PathBuf> {
        Some(PathBuf::from("/"))
    }
    pub fn physical_disk(_root: &Path) -> Option<u32> {
        None
    }
    pub fn list() -> Vec<Volume> {
        Vec::new()
    }
}
