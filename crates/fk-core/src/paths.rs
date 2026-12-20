//! Where FileKnight keeps its own data.
//!
//! Normal mode: `%APPDATA%\FileKnight`. Portable mode: if a file named
//! `portable` sits next to the executable, data lives in `<exe dir>\data`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// Force the data directory (used by tests and the `--data-dir` flag).
/// Has no effect after the first call to [`data_dir`].
pub fn set_data_dir_override(dir: PathBuf) {
    let _ = OVERRIDE.set(dir);
}

/// The forced data directory, if any (passed on to child processes).
pub fn data_dir_override() -> Option<PathBuf> {
    OVERRIDE.get().cloned()
}

pub fn is_portable() -> bool {
    exe_dir().map(|d| d.join("portable").exists()).unwrap_or(false)
}

pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// Root data directory; created on first use.
pub fn data_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = if let Some(d) = OVERRIDE.get() {
            d.clone()
        } else if is_portable() {
            exe_dir().unwrap().join("data")
        } else {
            std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("FileKnight")
        };
        let _ = std::fs::create_dir_all(&dir);
        dir
    })
    .clone()
}

fn sub(name: &str) -> PathBuf {
    let p = data_dir().join(name);
    let _ = std::fs::create_dir_all(&p);
    p
}

pub fn state_file() -> PathBuf {
    data_dir().join("state.json")
}
pub fn locks_dir() -> PathBuf {
    sub("locks")
}
pub fn logs_dir() -> PathBuf {
    sub("logs")
}
pub fn control_dir() -> PathBuf {
    sub("control")
}

/// A local, per-user default vault root on the system drive.
pub fn local_vault_root() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(data_dir)
        .join("FileKnight")
        .join("Vault")
}
