//! Guard rails: places the Knight must never clear wholesale.

use fk_core::fsutil::{is_within, normalize};
use std::path::{Path, PathBuf};

fn env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty())
}

/// Locations that may never be a cleaning root themselves.
fn exact_forbidden() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "ProgramData", "PUBLIC", "OneDrive"]
        .iter()
        .filter_map(|n| env(n))
        .collect();
    if let Some(home) = env("USERPROFILE") {
        for k in ["Desktop", "Documents", "Downloads", "Pictures", "Music", "Videos", "Saved Games", "Favorites", "OneDrive", "AppData", "AppData\\LocalLow"] {
            v.push(home.join(k));
        }
        if let Some(users) = home.parent() {
            v.push(users.to_path_buf());
        }
    }
    v
}

/// Locations nothing inside of which may be a custom cleaning root.
fn tree_forbidden() -> Vec<PathBuf> {
    ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
        .iter()
        .filter_map(|n| env(n))
        .chain(env("ProgramData").map(|p| p.join("Microsoft")))
        .collect()
}

fn is_drive_root(p: &Path) -> bool {
    !normalize(p).components().any(|c| matches!(c, std::path::Component::Normal(_)))
}

/// Hard stop for any root a rule expands to (built-in or custom): a drive
/// root or a top-level personal/system folder is never cleared wholesale.
pub fn is_forbidden_root(p: &Path) -> bool {
    if is_drive_root(p) {
        return true;
    }
    let n = normalize(p);
    exact_forbidden().iter().any(|f| normalize(f) == n)
        || env("SystemRoot").is_some_and(|w| normalize(&w) == n)
        || ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"].iter().filter_map(|k| env(k)).any(|f| normalize(&f) == n)
}

/// Check a folder the user wants to add. `protected` are paths File Hydra
/// guards (sources and vaults); the Knight never touches those.
pub fn validate_custom(path: &Path, protected: &[PathBuf]) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Choose a full folder path.".into());
    }
    if !path.is_dir() {
        return Err("That folder doesn't exist.".into());
    }
    if is_forbidden_root(path) {
        return Err("That folder is too important to clear wholesale. Pick a specific sub-folder instead.".into());
    }
    if let Some(f) = tree_forbidden().iter().find(|f| is_within(path, f)) {
        return Err(format!("Folders inside {} are managed by Windows or installed programs.", f.display()));
    }
    for p in protected {
        if is_within(path, p) || is_within(p, path) {
            return Err(format!("That overlaps '{}', which File Hydra protects.", p.display()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_obvious_roots() {
        assert!(is_forbidden_root(Path::new("C:\\")));
        if let Some(h) = env("USERPROFILE") {
            assert!(is_forbidden_root(&h));
            assert!(is_forbidden_root(&h.join("Documents")));
            assert!(!is_forbidden_root(&h.join("Documents\\old logs")));
        }
        if let Some(w) = env("SystemRoot") {
            assert!(validate_custom(&w.join("System32"), &[]).is_err());
        }
    }

    #[test]
    fn hydra_overlap_rejected() {
        let d = tempfile::tempdir().unwrap();
        let inner = d.path().join("x");
        std::fs::create_dir_all(&inner).unwrap();
        assert!(validate_custom(&inner, &[d.path().to_path_buf()]).is_err());
        assert!(validate_custom(d.path(), std::slice::from_ref(&inner)).is_err());
        assert!(validate_custom(&inner, &[]).is_ok());
    }
}
