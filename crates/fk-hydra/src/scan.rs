//! Walk a backup source and collect what's in it.

use crate::repo::SourceKind;
use anyhow::{bail, Result};
use globset::GlobSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub rel: String,
    pub abs: PathBuf,
    pub size: u64,
    pub mtime_ns: i128,
}

#[derive(Debug, Default)]
pub struct SourceScan {
    pub files: Vec<SourceFile>,
    pub empty_dirs: Vec<String>,
    /// `(relative path, error)` for things we couldn't read.
    pub errors: Vec<(String, String)>,
}

pub fn mtime_ns(t: SystemTime) -> i128 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    }
}

pub fn system_time(ns: i128) -> SystemTime {
    if ns >= 0 {
        UNIX_EPOCH + std::time::Duration::from_nanos(ns as u64)
    } else {
        UNIX_EPOCH - std::time::Duration::from_nanos((-ns) as u64)
    }
}

pub fn source_kind(source: &Path) -> Result<SourceKind> {
    let md = fs::metadata(source).map_err(|e| anyhow::anyhow!("source '{}' unavailable: {e}", source.display()))?;
    Ok(if md.is_dir() { SourceKind::Dir } else { SourceKind::File })
}

/// Collect files under `source`. Symlinks and junctions are not followed
/// (they could loop or point outside the source). Anything under `skip`
/// (e.g. a vault root) is ignored as a safety net.
pub fn scan(source: &Path, excludes: &GlobSet, skip: &[PathBuf]) -> Result<(SourceKind, SourceScan)> {
    let kind = source_kind(source)?;
    let mut out = SourceScan::default();
    if kind == SourceKind::File {
        let md = fs::metadata(source)?;
        let name = source.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
        out.files.push(SourceFile {
            rel: name,
            abs: source.to_path_buf(),
            size: md.len(),
            mtime_ns: mtime_ns(md.modified()?),
        });
        return Ok((kind, out));
    }

    let skip: Vec<PathBuf> = skip.iter().map(|p| fk_core::fsutil::normalize(p)).collect();
    let mut stack: Vec<(PathBuf, String)> = vec![(source.to_path_buf(), String::new())];
    while let Some((dir, rel_dir)) = stack.pop() {
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                if rel_dir.is_empty() {
                    bail!("can't read '{}': {e}", dir.display());
                }
                out.errors.push((rel_dir, e.to_string()));
                continue;
            }
        };
        let mut any_child = false;
        for ent in rd {
            let ent = match ent {
                Ok(e) => e,
                Err(e) => {
                    out.errors.push((rel_dir.clone(), e.to_string()));
                    continue;
                }
            };
            let name = ent.file_name().to_string_lossy().to_string();
            let rel = if rel_dir.is_empty() { name.clone() } else { format!("{rel_dir}/{name}") };
            if excludes.is_match(&rel) {
                continue;
            }
            let path = ent.path();
            let Ok(ft) = ent.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if !skip.is_empty() {
                let n = fk_core::fsutil::normalize(&path);
                if skip.iter().any(|s| n.starts_with(s)) {
                    continue;
                }
            }
            any_child = true;
            if ft.is_dir() {
                stack.push((path, rel));
            } else if ft.is_file() {
                match ent.metadata() {
                    Ok(md) => out.files.push(SourceFile {
                        rel,
                        abs: path,
                        size: md.len(),
                        mtime_ns: md.modified().map(mtime_ns).unwrap_or(0),
                    }),
                    Err(e) => out.errors.push((rel, e.to_string())),
                }
            }
        }
        if !any_child && !rel_dir.is_empty() {
            out.empty_dirs.push(rel_dir);
        }
    }
    out.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok((kind, out))
}
