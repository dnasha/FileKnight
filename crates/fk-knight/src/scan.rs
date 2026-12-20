//! Survey the realm: measure what each rule could reclaim.

use crate::rules::{Kind, Rule};
use crate::safety::is_forbidden_root;
use fk_core::fsutil::normalize;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Context shared by scan and clean.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub elevated: bool,
    /// Lower-cased running executable names.
    pub running: HashSet<String>,
    /// Never touch anything inside these (File Hydra sources and vaults).
    pub protected: Vec<PathBuf>,
}

impl Context {
    pub fn current(protected: Vec<PathBuf>) -> Context {
        Context {
            elevated: fk_core::elevation::is_elevated(),
            running: fk_core::process::running_process_names(),
            protected,
        }
    }

    pub fn is_protected(&self, p: &Path) -> bool {
        let n = normalize(p);
        self.protected.iter().any(|x| n.starts_with(normalize(x)))
    }

    pub fn blocking_apps(&self, rule: &Rule) -> Vec<String> {
        rule.close_apps.iter().filter(|a| self.running.contains(&a.to_lowercase())).cloned().collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub path: PathBuf,
    pub size: u64,
    #[serde(default)]
    pub modified: Option<SystemTime>,
}

/// A chunk of a finding for the size map: one top-level entry under a root.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Block {
    pub label: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub files: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Ready,
    Empty,
    /// Close these apps first.
    Blocked(Vec<String>),
    /// Some of it needs administrator rights to read or clean.
    NeedsAdmin,
    /// Cleaned by a Windows tool.
    Delegated,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    pub rule: Rule,
    pub roots: Vec<PathBuf>,
    pub candidates: Vec<Candidate>,
    pub blocks: Vec<Block>,
    pub bytes: u64,
    pub files: u64,
    /// Files kept because they're too recent.
    pub kept_recent: u64,
    /// Folders we weren't allowed to read.
    pub denied: u64,
    pub status: Status,
}

impl Finding {
    /// Can this be cleaned right now by the Knight itself?
    pub fn cleanable(&self) -> bool {
        // NeedsAdmin only appears when not elevated; those areas wait for a restart as administrator.
        self.bytes > 0 && self.status == Status::Ready
    }
}

/// Expand `%VAR%` references. `None` if a variable is undefined.
pub fn expand_env(spec: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = spec;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = after.find('%')?;
        let val = std::env::var(&after[..end]).ok().filter(|v| !v.is_empty())?;
        out.push_str(&val);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// Expand a path spec into existing paths, resolving `*`/`?` segments.
pub fn expand_spec(spec: &str) -> Vec<PathBuf> {
    let Some(s) = expand_env(spec) else { return vec![] };
    let mut current: Vec<PathBuf> = vec![PathBuf::new()];
    for (i, seg) in s.split(['\\', '/']).enumerate() {
        if seg.is_empty() {
            continue;
        }
        let wild = seg.contains('*') || seg.contains('?');
        let mut next = Vec::new();
        for base in &current {
            if !wild {
                next.push(if i == 0 { PathBuf::from(format!("{seg}\\")) } else { base.join(seg) });
                continue;
            }
            let Ok(g) = GlobBuilder::new(seg).case_insensitive(true).build() else { continue };
            let m = g.compile_matcher();
            if let Ok(rd) = fs::read_dir(base) {
                for e in rd.flatten() {
                    if m.is_match(e.file_name()) && !e.file_type().map(|t| t.is_symlink()).unwrap_or(true) {
                        next.push(e.path());
                    }
                }
            }
        }
        current = next;
    }
    current.into_iter().filter(|p| p.exists()).collect()
}

fn patterns(rule: &Rule) -> Option<GlobSet> {
    if rule.patterns.is_empty() {
        return None;
    }
    let mut b = GlobSetBuilder::new();
    for p in &rule.patterns {
        if let Ok(g) = GlobBuilder::new(p).case_insensitive(true).build() {
            b.add(g);
        }
    }
    b.build().ok()
}

/// Newest of modified/created, so a freshly copied-in old file still counts as new.
pub fn freshness(md: &fs::Metadata) -> SystemTime {
    let m = md.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let c = md.created().unwrap_or(SystemTime::UNIX_EPOCH);
    m.max(c)
}

pub fn too_recent(md: &fs::Metadata, min_age_days: u32) -> bool {
    if min_age_days == 0 {
        return false;
    }
    let age = SystemTime::now().duration_since(freshness(md)).unwrap_or(Duration::ZERO);
    age < Duration::from_secs(min_age_days as u64 * 86_400)
}

/// Measure one rule.
pub fn scan_rule(rule: &Rule, ctx: &Context) -> Finding {
    let mut f = Finding {
        rule: rule.clone(),
        roots: vec![],
        candidates: vec![],
        blocks: vec![],
        bytes: 0,
        files: 0,
        kept_recent: 0,
        denied: 0,
        status: Status::Ready,
    };

    if rule.kind == Kind::RecycleBin {
        if let Some((bytes, items)) = fk_core::recycle::bin_info() {
            f.bytes = bytes;
            f.files = items;
            f.blocks.push(Block { label: "Recycle Bin".into(), path: PathBuf::new(), bytes, files: items });
        }
        f.status = if f.bytes == 0 { Status::Empty } else { Status::Ready };
        return f;
    }

    let globs = patterns(rule);
    let mut roots: Vec<PathBuf> = rule.paths.iter().flat_map(|s| expand_spec(s)).collect();
    // Drop forbidden roots, protected roots, and roots nested in another root.
    roots.retain(|r| !is_forbidden_root(r) && !ctx.is_protected(r));
    roots.sort_by_key(|r| normalize(r));
    roots.dedup_by(|b, a| normalize(b).starts_with(normalize(a)));
    f.roots = roots.clone();

    let mut block_map: HashMap<PathBuf, (u64, u64)> = HashMap::new();
    for root in &roots {
        let Ok(md) = fs::symlink_metadata(root) else { continue };
        if md.is_file() {
            // A rule may name a single file (e.g. MEMORY.DMP).
            if let Some(g) = &globs
                && !root.file_name().is_some_and(|n| g.is_match(n)) {
                    continue;
                }
            if too_recent(&md, rule.min_age_days) {
                f.kept_recent += 1;
                continue;
            }
            f.candidates.push(Candidate { path: root.clone(), size: md.len(), modified: md.modified().ok() });
            let e = block_map.entry(root.clone()).or_default();
            e.0 += md.len();
            e.1 += 1;
            continue;
        }
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let rd = match fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(_) => {
                    f.denied += 1;
                    continue;
                }
            };
            for e in rd.flatten() {
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_symlink() {
                    continue; // never follow links or junctions out of the root
                }
                let path = e.path();
                if ft.is_dir() {
                    if rule.recursive && !ctx.is_protected(&path) {
                        stack.push(path);
                    }
                    continue;
                }
                if let Some(g) = &globs
                    && !g.is_match(e.file_name()) {
                        continue;
                    }
                let Ok(md) = e.metadata() else { continue };
                if too_recent(&md, rule.min_age_days) {
                    f.kept_recent += 1;
                    continue;
                }
                if ctx.is_protected(&path) {
                    continue;
                }
                // Size-map block = first component below the root.
                let top = path
                    .strip_prefix(root)
                    .ok()
                    .and_then(|r| r.components().next())
                    .map(|c| root.join(c.as_os_str()))
                    .unwrap_or_else(|| path.clone());
                let b = block_map.entry(top).or_default();
                b.0 += md.len();
                b.1 += 1;
                f.candidates.push(Candidate { path, size: md.len(), modified: md.modified().ok() });
            }
        }
    }
    f.bytes = f.candidates.iter().map(|c| c.size).sum();
    f.files = f.candidates.len() as u64;

    let mut blocks: Vec<Block> = block_map
        .into_iter()
        .map(|(path, (bytes, files))| {
            // "Cache\Cache_Data" reads better than a bare "Cache_Data".
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.display().to_string());
            let parent = path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string());
            let label = match parent {
                Some(p) => format!("{p}\\{name}"),
                None => name,
            };
            Block { label, path, bytes, files }
        })
        .collect();
    blocks.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    const MAX_BLOCKS: usize = 40;
    if blocks.len() > MAX_BLOCKS {
        let rest = blocks.split_off(MAX_BLOCKS - 1);
        let (bytes, files) = rest.iter().fold((0, 0), |a, b| (a.0 + b.bytes, a.1 + b.files));
        blocks.push(Block { label: format!("{} more", rest.len()), path: PathBuf::new(), bytes, files });
    }
    f.blocks = blocks;

    f.status = if let Kind::Delegated(_) = rule.kind {
        Status::Delegated
    } else if f.bytes == 0 && !(rule.needs_admin && !ctx.elevated && f.denied > 0) {
        Status::Empty
    } else if !ctx.blocking_apps(rule).is_empty() {
        Status::Blocked(ctx.blocking_apps(rule))
    } else if rule.needs_admin && !ctx.elevated {
        Status::NeedsAdmin
    } else {
        Status::Ready
    };
    f
}

/// Measure every rule in parallel. `progress(done, total, rule name)`.
pub fn scan_all(rules: &[Rule], ctx: &Context, progress: &(dyn Fn(usize, usize, &str) + Sync)) -> Vec<Finding> {
    let done = std::sync::atomic::AtomicUsize::new(0);
    let total = rules.len();
    rules
        .par_iter()
        .map(|r| {
            let f = scan_rule(r, ctx);
            let d = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            progress(d, total, &r.name);
            f
        })
        .collect()
}
