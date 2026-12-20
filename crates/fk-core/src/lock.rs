//! Cross-process exclusive locks backed by OS file locks.
//!
//! The OS releases the lock when the holder exits or crashes, so a stale lock
//! file on disk never blocks anyone.

use anyhow::Result;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct FileLock {
    _file: File,
    pub path: PathBuf,
}

impl FileLock {
    /// Try once; `Ok(None)` means someone else holds it.
    pub fn try_acquire(path: &Path) -> Result<Option<FileLock>> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(FileLock { _file: file, path: path.to_path_buf() })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }

    /// Retry until acquired or `timeout` elapses.
    pub fn acquire_timeout(path: &Path, timeout: Duration) -> Result<Option<FileLock>> {
        let start = Instant::now();
        loop {
            if let Some(l) = Self::try_acquire(path)? {
                return Ok(Some(l));
            }
            if start.elapsed() >= timeout {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Is the lock currently held by anybody (including this process)?
    pub fn is_held(path: &Path) -> bool {
        match Self::try_acquire(path) {
            Ok(Some(_l)) => false,
            Ok(None) => true,
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.lock");
        let l = FileLock::try_acquire(&p).unwrap().unwrap();
        assert!(FileLock::try_acquire(&p).unwrap().is_none());
        drop(l);
        assert!(FileLock::try_acquire(&p).unwrap().is_some());
    }
}
