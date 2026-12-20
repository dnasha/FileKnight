//! Clear what a scan found, with every file re-checked first.

use crate::rules::Kind;
use crate::scan::{too_recent, Context, Finding, Status};
use fk_core::fsutil::normalize;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// Move to the Recycle Bin (space is freed when the bin is emptied).
    RecycleBin,
    /// Delete immediately.
    Permanent,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CleanReport {
    pub files: u64,
    pub bytes: u64,
    /// Bytes freed by emptying the Recycle Bin.
    pub bin_bytes: u64,
    pub in_use: u64,
    pub changed: u64,
    pub failed: u64,
    pub dirs_removed: u64,
    /// Rules skipped because an app that uses them is running.
    pub skipped_rules: Vec<(String, Vec<String>)>,
    pub per_rule: Vec<(String, u64)>,
    pub mode: Option<Mode>,
}

impl CleanReport {
    pub fn summary(&self) -> String {
        let h = fk_core::human_bytes;
        let mut s = match self.mode {
            Some(Mode::RecycleBin) => format!("Moved {} file(s), {} to the Recycle Bin", self.files, h(self.bytes)),
            _ => format!("Removed {} file(s), freeing {}", self.files, h(self.bytes)),
        };
        if self.bin_bytes > 0 {
            s += &format!("; emptied the Recycle Bin ({})", h(self.bin_bytes));
        }
        let skipped = self.in_use + self.changed + self.failed;
        if skipped > 0 {
            s += &format!("; {skipped} file(s) left alone (in use or changed)");
        }
        if !self.skipped_rules.is_empty() {
            let apps: Vec<String> = self.skipped_rules.iter().flat_map(|(_, a)| a.clone()).collect();
            s += &format!("; skipped {} area(s) while {} runs", self.skipped_rules.len(), apps.join(", "));
        }
        s
    }

    /// Space actually freed on disk now.
    pub fn freed_now(&self) -> u64 {
        self.bin_bytes + if self.mode == Some(Mode::Permanent) { self.bytes } else { 0 }
    }
}

/// Is `p` currently open by someone else (or not deletable by us)?
fn in_use(p: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const DELETE: u32 = 0x0001_0000;
        fs::OpenOptions::new().access_mode(DELETE).share_mode(0).open(p).is_err()
    }
    #[cfg(not(windows))]
    {
        let _ = p;
        false
    }
}

fn clear_readonly(p: &Path) {
    if let Ok(md) = fs::metadata(p) {
        let mut perm = md.permissions();
        if perm.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = fs::set_permissions(p, perm);
        }
    }
}

/// Clean the given findings. `progress(done files, total files, area)`.
pub fn clean(findings: &[&Finding], mode: Mode, ctx: &Context, progress: &(dyn Fn(u64, u64, &str) + Sync)) -> CleanReport {
    let mut r = CleanReport { mode: Some(mode), ..Default::default() };
    let total: u64 = findings.iter().map(|f| f.candidates.len() as u64).sum();
    let mut done = 0u64;

    // Empty the bin first, so files recycled below aren't swept away with it.
    if let Some(bin) = findings.iter().find(|f| f.rule.kind == Kind::RecycleBin) {
        progress(0, total, &bin.rule.name);
        let before = fk_core::recycle::bin_info().map(|b| b.0).unwrap_or(bin.bytes);
        if fk_core::recycle::empty_bin().is_ok() {
            r.bin_bytes = before;
            r.per_rule.push((bin.rule.id.clone(), before));
        }
    }

    for f in findings.iter().filter(|f| f.rule.kind == Kind::Files) {
        let apps = ctx.blocking_apps(&f.rule);
        if !apps.is_empty() {
            done += f.candidates.len() as u64;
            r.skipped_rules.push((f.rule.id.clone(), apps));
            continue;
        }
        if matches!(f.status, Status::Delegated) {
            continue;
        }
        let roots: Vec<PathBuf> = f.roots.iter().map(|p| normalize(p)).collect();
        let mut ok: Vec<(PathBuf, u64)> = Vec::new();
        for c in &f.candidates {
            done += 1;
            if done.is_multiple_of(200) {
                progress(done, total, &f.rule.name);
            }
            // Re-check everything: still inside its root, not protected,
            // still a plain file, still old enough.
            let n = normalize(&c.path);
            if !roots.iter().any(|root| n.starts_with(root)) || ctx.is_protected(&c.path) {
                r.failed += 1;
                continue;
            }
            let Ok(md) = fs::symlink_metadata(&c.path) else { continue }; // already gone
            if !md.is_file() || md.len() != c.size || c.modified.is_none()
                || md.modified().ok() != c.modified || too_recent(&md, f.rule.min_age_days) {
                r.changed += 1;
                continue;
            }
            match mode {
                Mode::Permanent => {
                    let mut res = fs::remove_file(&c.path);
                    if res.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied) {
                        clear_readonly(&c.path);
                        res = fs::remove_file(&c.path);
                    }
                    match res {
                        Ok(()) => ok.push((c.path.clone(), md.len())),
                        Err(e) if e.raw_os_error() == Some(32) || e.raw_os_error() == Some(33) => r.in_use += 1,
                        Err(_) => r.failed += 1,
                    }
                }
                Mode::RecycleBin => {
                    if in_use(&c.path) {
                        r.in_use += 1;
                    } else {
                        ok.push((c.path.clone(), md.len()));
                    }
                }
            }
        }
        if mode == Mode::RecycleBin {
            ok = recycle_in_chunks(ok, &mut r);
        }
        let bytes: u64 = ok.iter().map(|(_, s)| *s).sum();
        r.files += ok.len() as u64;
        r.bytes += bytes;
        r.per_rule.push((f.rule.id.clone(), bytes));
        progress(done, total, &f.rule.name);
        // Tidy empty folders only where the rule owns the whole tree.
        let owns_tree = f.rule.recursive && f.rule.patterns.is_empty();
        for root in f.roots.iter().filter(|_| owns_tree) {
            if root.is_dir() {
                r.dirs_removed += remove_empty_dirs(root, ctx);
            }
        }
    }
    r
}

/// Recycle in batches; if a batch fails, retry its files one by one.
fn recycle_in_chunks(files: Vec<(PathBuf, u64)>, r: &mut CleanReport) -> Vec<(PathBuf, u64)> {
    let mut done = Vec::new();
    for chunk in files.chunks(256) {
        let paths: Vec<&Path> = chunk.iter().map(|(p, _)| p.as_path()).collect();
        if fk_core::recycle::move_to_recycle_bin(&paths).is_ok() {
            // A batch can partly succeed; count what is really gone.
            for (p, s) in chunk {
                if !matches!(p.try_exists(), Ok(false)) {
                    r.failed += 1;
                } else {
                    done.push((p.clone(), *s));
                }
            }
            continue;
        }
        for (p, s) in chunk {
            // Already gone (the batch got it), or recycled on its own now.
            if matches!(p.try_exists(), Ok(false)) || (fk_core::recycle::move_to_recycle_bin(&[p]).is_ok()
                && matches!(p.try_exists(), Ok(false))) {
                done.push((p.clone(), *s));
            } else {
                r.failed += 1;
            }
        }
    }
    done
}

/// Remove now-empty folders beneath `root` (never `root` itself).
fn remove_empty_dirs(root: &Path, ctx: &Context) -> u64 {
    fn walk(dir: &Path, root: &Path, ctx: &Context, n: &mut u64) -> bool {
        let Ok(rd) = fs::read_dir(dir) else { return false };
        let mut empty = true;
        for e in rd.flatten() {
            let is_dir = e.file_type().map(|t| t.is_dir() && !t.is_symlink()).unwrap_or(false);
            if is_dir && !ctx.is_protected(&e.path()) {
                if !walk(&e.path(), root, ctx, n) {
                    empty = false;
                }
            } else {
                empty = false;
            }
        }
        if empty && dir != root && fs::remove_dir(dir).is_ok() {
            *n += 1;
            return true;
        }
        false
    }
    let mut n = 0;
    walk(root, root, ctx, &mut n);
    n
}
