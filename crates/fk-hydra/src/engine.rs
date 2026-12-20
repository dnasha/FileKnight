//! The Hydra engine: back up, check, heal and restore one target across all
//! of its heads (vault replicas).

use crate::config::{build_excludes, Target};
use crate::repo::{copy_hashing, Entry, Hash, ObjectState, Repo, RepoInfo, Snapshot, SourceKind};
use crate::scan::{self, system_time};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// Progress callback: `(stage, done, total)`.
pub type Progress<'a> = &'a (dyn Fn(&str, u64, u64) + Sync);

pub fn no_progress(_: &str, _: u64, _: u64) {}

/// An open head of a target.
struct Head {
    root: PathBuf,
    repo: Repo,
}

fn repo_info(t: &Target) -> RepoInfo {
    RepoInfo { format: crate::repo::FORMAT, target_id: t.id.clone(), name: t.name.clone(), source: t.source.clone() }
}

/// Is the drive / share holding this vault root present right now?
fn root_reachable(root: &Path) -> bool {
    match fk_core::disks::volume_root(root) {
        Some(v) => v.exists(),
        None => root.exists(),
    }
}

/// Open (creating if needed) every reachable head. Unreachable ones are
/// returned with the reason.
fn open_heads(t: &Target, create: bool) -> (Vec<Head>, Vec<(PathBuf, String)>) {
    let mut ok = Vec::new();
    let mut bad = Vec::new();
    for root in &t.replicas {
        let repo = Repo::at(t.repo_dir(root));
        if !root_reachable(root) {
            bad.push((root.clone(), "drive not connected".to_string()));
            continue;
        }
        if create {
            if let Err(e) = repo.init(&repo_info(t)) {
                bad.push((root.clone(), format!("{e:#}")));
                continue;
            }
        } else if !repo.exists() {
            bad.push((root.clone(), "no backups here yet".to_string()));
            continue;
        }
        ok.push(Head { root: root.clone(), repo });
    }
    (ok, bad)
}

/// Newest intact snapshot across the given heads.
fn latest_snapshot(heads: &[Head]) -> Option<Snapshot> {
    let mut best: Option<Snapshot> = None;
    for h in heads {
        if let Ok(ids) = h.repo.snapshot_ids() {
            for id in ids.iter().rev() {
                if best.as_ref().is_some_and(|b| b.id >= *id) {
                    break;
                }
                if let Ok(s) = h.repo.load_snapshot(id) {
                    best = Some(s);
                    break;
                }
            }
        }
    }
    best
}

// ---------------------------------------------------------------- backup ---

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BackupReport {
    /// New version id, or `None` when nothing changed.
    pub snapshot_id: Option<String>,
    pub files: usize,
    pub changed_files: usize,
    /// New content written per head (deduplicated).
    pub bytes_written: u64,
    pub heads_written: Vec<PathBuf>,
    pub heads_failed: Vec<(PathBuf, String)>,
    /// Files we couldn't read this time (locked, vanished, kept changing).
    /// Their previous version is carried forward when there is one.
    pub skipped: Vec<(String, String)>,
    pub pruned: usize,
    pub freed: u64,
}

impl BackupReport {
    pub fn summary(&self) -> String {
        let mut s = match &self.snapshot_id {
            Some(_) => format!(
                "Saved a new version: {} changed of {} file(s), {} new data, {} head(s)",
                self.changed_files,
                self.files,
                fk_core::human_bytes(self.bytes_written),
                self.heads_written.len()
            ),
            None => format!("No changes ({} file(s))", self.files),
        };
        if !self.heads_failed.is_empty() {
            s += &format!("; {} head(s) unreachable", self.heads_failed.len());
        }
        if !self.skipped.is_empty() {
            s += &format!("; {} file(s) skipped", self.skipped.len());
        }
        s
    }
}

/// Back up `t` to every reachable head. Creates a new version only if
/// something changed.
pub fn backup(t: &Target, note: Option<&str>, progress: Progress) -> Result<BackupReport> {
    let excludes = build_excludes(&t.excludes)?;
    progress("Scanning source", 0, 0);
    let (kind, src) = scan::scan(&t.source, &excludes, &t.replicas)?;

    let (heads, mut failed) = open_heads(t, true);
    if heads.is_empty() {
        bail!("No backup location is reachable");
    }
    let prev = latest_snapshot(&heads);
    let prev_map: HashMap<&str, &Entry> =
        prev.iter().flat_map(|s| s.entries.iter().map(|e| (e.path.as_str(), e))).collect();

    let total_bytes: u64 = src.files.iter().map(|f| f.size).sum();
    let done_bytes = AtomicU64::new(0);
    let written = AtomicU64::new(0);
    let changed = AtomicU64::new(0);
    let head_errors: Mutex<HashMap<usize, String>> = Mutex::new(HashMap::new());
    let skipped: Mutex<Vec<(String, String)>> = Mutex::new(src.errors.clone());

    let alive = |errs: &Mutex<HashMap<usize, String>>, i: usize| !errs.lock().unwrap().contains_key(&i);

    let entries: Vec<Entry> = src
        .files
        .par_iter()
        .filter_map(|f| {
            let finish = |e: Option<Entry>| {
                let d = done_bytes.fetch_add(f.size, Ordering::Relaxed) + f.size;
                progress("Backing up", d, total_bytes);
                e
            };
            // Fast path: unchanged size + mtime and every head has the content.
            if let Some(p) = prev_map.get(f.rel.as_str())
                && p.size == f.size
                    && p.mtime_ns == f.mtime_ns
                    && heads.iter().all(|h| h.repo.has_object(&p.hash, p.size))
                {
                    return finish(Some((*p).clone()));
                }
            match store_file(f, &heads, &head_errors, &alive) {
                Ok((entry, bytes)) => {
                    written.fetch_add(bytes, Ordering::Relaxed);
                    if prev_map.get(f.rel.as_str()).map(|p| p.hash != entry.hash).unwrap_or(true) {
                        changed.fetch_add(1, Ordering::Relaxed);
                    }
                    finish(Some(entry))
                }
                Err(e) => {
                    skipped.lock().unwrap().push((f.rel.clone(), format!("{e:#}")));
                    // Keep the last good version of a locked/unstable file.
                    finish(prev_map.get(f.rel.as_str()).map(|p| (*p).clone()))
                }
            }
        })
        .collect();

    let head_errors = head_errors.into_inner().unwrap();
    let good: Vec<&Head> = heads.iter().enumerate().filter(|(i, _)| !head_errors.contains_key(i)).map(|(_, h)| h).collect();
    for (i, e) in &head_errors {
        failed.push((heads[*i].root.clone(), e.clone()));
    }
    if good.is_empty() {
        bail!("Every backup location failed: {}", failed.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>().join("; "));
    }

    let mut report = BackupReport {
        files: entries.len(),
        changed_files: changed.load(Ordering::Relaxed) as usize,
        bytes_written: written.load(Ordering::Relaxed),
        heads_failed: failed,
        skipped: skipped.into_inner().unwrap(),
        ..Default::default()
    };
    if let Some(p) = &prev {
        // Deleted files count as changes too.
        let now: HashSet<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        report.changed_files += p.entries.iter().filter(|e| !now.contains(e.path.as_str())).count();
    }

    let mut snap = Snapshot::new(t.source.clone(), kind, entries, src.empty_dirs);
    let unchanged = prev.as_ref().is_some_and(|p| p.same_content(&snap));
    if unchanged {
        // Bring any head that lacks the current version up to date.
        let p = prev.unwrap();
        for h in &good {
            if !h.repo.snapshot_path(&p.id).exists() {
                h.repo.write_snapshot(&p)?;
            }
        }
        report.heads_written = good.iter().map(|h| h.root.clone()).collect();
        return Ok(report);
    }

    snap.note = note.map(str::to_string);
    progress("Recording version", 0, 0);
    for h in &good {
        match h.repo.write_snapshot(&snap) {
            Ok(()) => report.heads_written.push(h.root.clone()),
            Err(e) => report.heads_failed.push((h.root.clone(), format!("{e:#}"))),
        }
    }
    if report.heads_written.is_empty() {
        bail!("Could not record the new version anywhere");
    }
    report.snapshot_id = Some(snap.id.clone());

    progress("Pruning old versions", 0, 0);
    for h in &good {
        let (pruned, freed) = prune(&h.repo, t.history_depth)?;
        report.pruned = report.pruned.max(pruned);
        report.freed += freed;
    }
    Ok(report)
}

/// Store one changed file in every head that lacks it. Returns the entry
/// and the bytes newly written to the first head.
fn store_file(
    f: &scan::SourceFile,
    heads: &[Head],
    head_errors: &Mutex<HashMap<usize, String>>,
    alive: &dyn Fn(&Mutex<HashMap<usize, String>>, usize) -> bool,
) -> Result<(Entry, u64)> {
    // Hash first: if every head already has this content, no write needed.
    let hash = crate::repo::hash_file(&f.abs)?;
    let mut need: Vec<usize> =
        (0..heads.len()).filter(|&i| alive(head_errors, i) && !heads[i].repo.has_object(&hash, f.size)).collect();
    if need.is_empty() {
        return Ok((Entry { path: f.rel.clone(), size: f.size, mtime_ns: f.mtime_ns, hash }, 0));
    }

    // Copy into the first head that needs it, making sure the file didn't
    // change mid-copy (a game writing its save, say). Retry a few times.
    let mut stored: Option<(Hash, u64, i128, usize)> = None;
    while stored.is_none() && !need.is_empty() {
        let i = need[0];
        let mut last_err = None;
        for attempt in 0..4 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(400 * attempt));
            }
            let before = fs::metadata(&f.abs)?;
            let (h, size) = match heads[i].repo.put_from_file(&f.abs) {
                Ok(v) => v,
                Err(e) => {
                    last_err = Some(e);
                    break;
                }
            };
            let after = fs::metadata(&f.abs)?;
            let m0 = before.modified().map(scan::mtime_ns).unwrap_or(0);
            let m1 = after.modified().map(scan::mtime_ns).unwrap_or(0);
            if m0 == m1 && before.len() == after.len() && size == after.len() {
                stored = Some((h, size, m1, i));
                break;
            }
            last_err = Some(anyhow!("file kept changing while being copied"));
        }
        if stored.is_none() {
            let e = last_err.unwrap_or_else(|| anyhow!("copy failed"));
            // A sharing violation is about the source file, not the head.
            if is_source_error(&e) {
                return Err(e);
            }
            head_errors.lock().unwrap().insert(i, format!("{e:#}"));
            need.remove(0);
        }
    }
    let Some((hash, size, mtime_ns, primary)) = stored else {
        bail!("no head could store the file");
    };
    for &i in need.iter().skip(1) {
        if !alive(head_errors, i) || heads[i].repo.has_object(&hash, size) {
            continue;
        }
        if let Err(e) = heads[i].repo.put_from_repo(&heads[primary].repo, &hash) {
            head_errors.lock().unwrap().insert(i, format!("{e:#}"));
        }
    }
    Ok((Entry { path: f.rel.clone(), size, mtime_ns, hash }, size))
}

fn is_source_error(e: &anyhow::Error) -> bool {
    let msg = format!("{e:#}");
    msg.starts_with("read ") || msg.contains("kept changing") || msg.contains("os error 32") || msg.contains("os error 33")
}

/// Keep the newest `depth` unpinned versions plus all pinned ones, then
/// drop unreferenced content.
fn prune(repo: &Repo, depth: u32) -> Result<(usize, u64)> {
    let scan = repo.scan_snapshots()?;
    let unpinned: Vec<&Snapshot> = scan.good.iter().filter(|s| !s.pinned).collect();
    let excess = unpinned.len().saturating_sub(depth as usize);
    for s in &unpinned[..excess] {
        repo.delete_snapshot(&s.id)?;
    }
    let freed = repo.collect_garbage()?;
    Ok((excess, freed))
}

// ---------------------------------------------------------------- health ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    Healthy,
    /// The source changed since the last backup.
    Stale,
    NeverBackedUp,
    /// Some head is offline, damaged, or behind, but every version is still
    /// intact somewhere.
    Degraded,
    /// No head is reachable.
    Offline,
    /// Some data is damaged in every head.
    Critical,
}

impl Health {
    pub fn label(self) -> &'static str {
        match self {
            Health::Healthy => "Healthy",
            Health::Stale => "Out of date",
            Health::NeverBackedUp => "Not backed up yet",
            Health::Degraded => "Wounded",
            Health::Offline => "Unreachable",
            Health::Critical => "Damaged",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeadStatus {
    Healthy,
    /// Reachable but has problems (see lists).
    Wounded,
    /// Reachable, no backups here yet.
    Empty,
    Offline,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeadReport {
    pub root: PathBuf,
    pub status: HeadStatus,
    pub detail: String,
    pub versions: usize,
    pub stored_bytes: u64,
    pub free_bytes: Option<u64>,
    pub missing_objects: Vec<Hash>,
    pub corrupt_objects: Vec<Hash>,
    pub bad_snapshots: Vec<String>,
    pub missing_snapshots: Vec<String>,
}

impl HeadReport {
    pub fn problems(&self) -> usize {
        self.missing_objects.len() + self.corrupt_objects.len() + self.bad_snapshots.len() + self.missing_snapshots.len()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthReport {
    pub checked_at: DateTime<Utc>,
    pub deep: bool,
    pub health: Health,
    pub summary: String,
    pub source_changed: bool,
    pub heads: Vec<HeadReport>,
    /// Content damaged or missing in every reachable head.
    pub unrecoverable: Vec<Hash>,
}

/// Check every head. `deep` re-hashes all stored content (slow but catches
/// silent bit-rot); otherwise only presence and size are checked.
pub fn check(t: &Target, deep: bool, progress: Progress) -> Result<HealthReport> {
    struct Loaded {
        root: PathBuf,
        repo: Option<Repo>,
        status: HeadStatus,
        detail: String,
        snaps: Vec<Snapshot>,
        bad: Vec<String>,
    }
    let mut loaded = Vec::new();
    for root in &t.replicas {
        let repo = Repo::at(t.repo_dir(root));
        if !root_reachable(root) {
            loaded.push(Loaded { root: root.clone(), repo: None, status: HeadStatus::Offline, detail: "Drive not connected".into(), snaps: vec![], bad: vec![] });
            continue;
        }
        if !repo.exists() {
            loaded.push(Loaded { root: root.clone(), repo: Some(repo), status: HeadStatus::Empty, detail: "No backups here yet".into(), snaps: vec![], bad: vec![] });
            continue;
        }
        match repo.scan_snapshots() {
            Ok(s) => loaded.push(Loaded { root: root.clone(), repo: Some(repo), status: HeadStatus::Healthy, detail: String::new(), snaps: s.good, bad: s.bad }),
            Err(e) => loaded.push(Loaded { root: root.clone(), repo: Some(repo), status: HeadStatus::Offline, detail: format!("Can't read: {e}"), snaps: vec![], bad: vec![] }),
        }
    }

    // Every version known anywhere (by id) — what each head should hold.
    let mut all_versions: BTreeMap<String, &Snapshot> = BTreeMap::new();
    for l in &loaded {
        for s in &l.snaps {
            all_versions.entry(s.id.clone()).or_insert(s);
        }
    }

    let total_objects: u64 = loaded
        .iter()
        .map(|l| l.snaps.iter().flat_map(|s| s.entries.iter().map(|e| &e.hash)).collect::<HashSet<_>>().len() as u64)
        .sum();
    let done = AtomicU64::new(0);

    let mut heads = Vec::new();
    // hash -> (heads that hold it intact, heads where it's broken)
    let mut object_ok: HashMap<Hash, usize> = HashMap::new();
    let mut object_bad: HashSet<Hash> = HashSet::new();
    for l in &loaded {
        let mut hr = HeadReport {
            root: l.root.clone(),
            status: l.status,
            detail: l.detail.clone(),
            versions: l.snaps.len(),
            stored_bytes: 0,
            free_bytes: fk_core::disks::space_for(&l.root).map(|(f, _)| f),
            missing_objects: vec![],
            corrupt_objects: vec![],
            bad_snapshots: l.bad.clone(),
            missing_snapshots: vec![],
        };
        if let Some(repo) = l.repo.as_ref().filter(|_| l.status == HeadStatus::Healthy) {
            let mut wanted: HashMap<&str, u64> = HashMap::new();
            for s in &l.snaps {
                for e in &s.entries {
                    wanted.insert(&e.hash, e.size);
                }
            }
            let results: Vec<(String, ObjectState)> = wanted
                .par_iter()
                .map(|(h, size)| {
                    let st = repo.check_object(h, *size, deep);
                    let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                    progress(if deep { "Deep-checking every copy" } else { "Checking copies" }, d, total_objects);
                    (h.to_string(), st)
                })
                .collect();
            for (h, st) in results {
                match st {
                    ObjectState::Ok => *object_ok.entry(h).or_default() += 1,
                    ObjectState::Missing => {
                        object_bad.insert(h.clone());
                        hr.missing_objects.push(h)
                    }
                    ObjectState::Corrupt => {
                        object_bad.insert(h.clone());
                        hr.corrupt_objects.push(h)
                    }
                }
            }
            let have: HashSet<&str> = l.snaps.iter().map(|s| s.id.as_str()).collect();
            hr.missing_snapshots =
                all_versions.keys().filter(|id| !have.contains(id.as_str()) && !l.bad.contains(id)).cloned().collect();
            hr.stored_bytes = repo.stored_bytes();
        } else if l.status == HeadStatus::Empty && !all_versions.is_empty() {
            hr.missing_snapshots = all_versions.keys().cloned().collect();
        }
        if hr.status == HeadStatus::Healthy && hr.problems() > 0 {
            hr.status = HeadStatus::Wounded;
            hr.detail = describe_head_problems(&hr);
        } else if hr.status == HeadStatus::Empty && !hr.missing_snapshots.is_empty() {
            hr.status = HeadStatus::Wounded;
            hr.detail = format!("Missing all {} version(s)", hr.missing_snapshots.len());
        } else if hr.status == HeadStatus::Healthy {
            hr.detail = format!("{} version(s), all intact", hr.versions);
        }
        heads.push(hr);
    }

    let unrecoverable: Vec<Hash> = object_bad.into_iter().filter(|h| !object_ok.contains_key(h)).collect();
    // A manifest damaged everywhere is also unrecoverable.
    let bad_everywhere = heads
        .iter()
        .flat_map(|h| h.bad_snapshots.iter())
        .filter(|id| !all_versions.contains_key(*id))
        .count();

    progress("Comparing with source", 0, 0);
    let latest = all_versions.values().next_back().copied();
    let source_changed = match latest {
        Some(s) => source_differs(t, s),
        None => true,
    };

    let reachable = heads.iter().filter(|h| h.status != HeadStatus::Offline).count();
    let health = if reachable == 0 {
        Health::Offline
    } else if !unrecoverable.is_empty() || bad_everywhere > 0 {
        Health::Critical
    } else if all_versions.is_empty() {
        Health::NeverBackedUp
    } else if heads.iter().any(|h| h.status != HeadStatus::Healthy) {
        Health::Degraded
    } else if source_changed {
        Health::Stale
    } else {
        Health::Healthy
    };

    let summary = match health {
        Health::Healthy => format!("All {} head(s) hold every version intact", heads.len()),
        Health::Stale => "Copies are intact, but the source changed since the last backup".into(),
        Health::NeverBackedUp => "Nothing backed up yet".into(),
        Health::Offline => "No backup location is reachable".into(),
        Health::Degraded => {
            let w = heads.iter().filter(|h| h.status != HeadStatus::Healthy).count();
            format!("{w} of {} head(s) need attention; every version is still safe elsewhere", heads.len())
        }
        Health::Critical => format!(
            "{} file version(s) are damaged in every head",
            unrecoverable.len() + bad_everywhere
        ),
    };

    Ok(HealthReport { checked_at: Utc::now(), deep, health, summary, source_changed, heads, unrecoverable })
}

fn describe_head_problems(h: &HeadReport) -> String {
    let mut parts = Vec::new();
    if !h.corrupt_objects.is_empty() {
        parts.push(format!("{} damaged file(s)", h.corrupt_objects.len()));
    }
    if !h.missing_objects.is_empty() {
        parts.push(format!("{} missing file(s)", h.missing_objects.len()));
    }
    if !h.bad_snapshots.is_empty() {
        parts.push(format!("{} damaged version record(s)", h.bad_snapshots.len()));
    }
    if !h.missing_snapshots.is_empty() {
        parts.push(format!("behind by {} version(s)", h.missing_snapshots.len()));
    }
    parts.join(", ")
}

/// Quick comparison of the live source against a version (size + mtime).
pub fn source_differs(t: &Target, s: &Snapshot) -> bool {
    let Ok(excludes) = build_excludes(&t.excludes) else { return true };
    let Ok((kind, now)) = scan::scan(&t.source, &excludes, &t.replicas) else { return true };
    if kind != s.kind || now.files.len() != s.entries.len() {
        return true;
    }
    let mut empty = now.empty_dirs.clone();
    empty.sort();
    if empty != s.empty_dirs {
        return true;
    }
    now.files
        .iter()
        .zip(&s.entries)
        .any(|(f, e)| f.rel != e.path || f.size != e.size || f.mtime_ns != e.mtime_ns)
}

// ---------------------------------------------------------------- repair ---

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RepairReport {
    pub restored_objects: usize,
    pub restored_versions: usize,
    pub quarantined_versions: Vec<String>,
    pub unrecoverable: Vec<String>,
}

impl RepairReport {
    pub fn summary(&self) -> String {
        if self.restored_objects + self.restored_versions == 0 && self.unrecoverable.is_empty() && self.quarantined_versions.is_empty() {
            return "Nothing needed healing".into();
        }
        let mut s = format!(
            "Regrew {} file copy(ies) and {} version record(s)",
            self.restored_objects, self.restored_versions
        );
        if !self.quarantined_versions.is_empty() {
            s += &format!("; set aside {} damaged version(s)", self.quarantined_versions.len());
        }
        if !self.unrecoverable.is_empty() {
            s += &format!("; {} could not be recovered", self.unrecoverable.len());
        }
        s
    }
}

/// Heal every reachable head from the healthy copies in the others (or, as
/// a last resort, from the live source when it still matches).
pub fn repair(t: &Target, progress: Progress) -> Result<RepairReport> {
    progress("Examining heads", 0, 0);
    let report = check(t, true, progress)?;
    let (heads, _) = open_heads(t, true);
    let mut out = RepairReport::default();
    if heads.is_empty() {
        bail!("No backup location is reachable");
    }

    // Gather intact manifests from everywhere.
    let mut versions: BTreeMap<String, Snapshot> = BTreeMap::new();
    for h in &heads {
        if let Ok(s) = h.repo.scan_snapshots() {
            for snap in s.good {
                versions.entry(snap.id.clone()).or_insert(snap);
            }
        }
    }

    for (hi, h) in heads.iter().enumerate() {
        let Some(hr) = report.heads.iter().find(|r| r.root == h.root) else { continue };
        // 1. Damaged manifests: replace from another head, else set aside.
        for id in &hr.bad_snapshots {
            if let Some(s) = versions.get(id) {
                h.repo.write_snapshot(s)?;
                out.restored_versions += 1;
            } else {
                let q = h.repo.dir.join("quarantine");
                fs::create_dir_all(&q)?;
                fs::rename(h.repo.snapshot_path(id), q.join(format!("{id}.json")))?;
                out.quarantined_versions.push(id.clone());
            }
        }
        // 2. Versions this head is missing.
        for id in &hr.missing_snapshots {
            if let Some(s) = versions.get(id) {
                h.repo.write_snapshot(s)?;
                out.restored_versions += 1;
            }
        }
        // 3. Every object its manifests need, re-checked deeply.
        let scan = h.repo.scan_snapshots()?;
        let mut wanted: HashMap<Hash, (u64, Option<(&str, i128)>)> = HashMap::new();
        for s in &scan.good {
            for e in &s.entries {
                wanted.insert(e.hash.clone(), (e.size, None));
            }
        }
        // Remember where each hash lives in the newest version, for the source fallback.
        if let Some(latest) = versions.values().next_back() {
            for e in &latest.entries {
                if let Some(w) = wanted.get_mut(&e.hash) {
                    w.1 = Some((e.path.as_str(), e.mtime_ns));
                }
            }
        }
        let suspects: Vec<(&Hash, &(u64, Option<(&str, i128)>))> = wanted
            .iter()
            .filter(|(hash, (size, _))| {
                hr.missing_objects.contains(hash)
                    || hr.corrupt_objects.contains(hash)
                    || h.repo.check_object(hash, *size, false) != ObjectState::Ok
            })
            .collect();
        let total = suspects.len() as u64;
        for (n, (hash, (size, src_hint))) in suspects.into_iter().enumerate() {
            progress("Regrowing heads", n as u64, total);
            let mut healed = false;
            for (di, donor) in heads.iter().enumerate() {
                if di == hi || donor.repo.check_object(hash, *size, false) != ObjectState::Ok {
                    continue;
                }
                if h.repo.put_from_repo(&donor.repo, hash).is_ok() {
                    healed = true;
                    break;
                }
            }
            if !healed
                && let Some((rel, mtime)) = src_hint {
                    let p = source_path(t, versions.values().next_back().unwrap().kind.clone(), rel);
                    let matches = fs::metadata(&p)
                        .ok()
                        .filter(|m| m.len() == *size)
                        .and_then(|m| m.modified().ok())
                        .map(|m| scan::mtime_ns(m) == *mtime)
                        .unwrap_or(false);
                    if matches && crate::repo::hash_file(&p).map(|x| &x == hash).unwrap_or(false) {
                        healed = h.repo.put_from_file(&p).map(|(got, _)| &got == hash).unwrap_or(false);
                    }
                }
            if healed {
                out.restored_objects += 1;
            } else if !out.unrecoverable.contains(hash) {
                out.unrecoverable.push(hash.clone());
            }
        }
        let _ = h.repo.collect_garbage();
    }
    Ok(out)
}

fn source_path(t: &Target, kind: SourceKind, rel: &str) -> PathBuf {
    match kind {
        SourceKind::File => t.source.clone(),
        SourceKind::Dir => t.source.join(rel.replace('/', "\\")),
    }
}

// --------------------------------------------------------------- restore ---

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreDest {
    /// Put the version back where it came from (a safety version of the
    /// current state is saved first).
    Original,
    /// Write it into this folder, leaving the source untouched.
    Folder(PathBuf),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RestoreReport {
    pub restored_to: PathBuf,
    pub files_written: usize,
    pub files_unchanged: usize,
    pub files_removed: usize,
    pub safety_snapshot: Option<String>,
    pub errors: Vec<(String, String)>,
}

/// Find an intact copy of a version in any head.
pub fn load_version(t: &Target, id: &str) -> Result<Snapshot> {
    let (heads, _) = open_heads(t, false);
    for h in &heads {
        if let Ok(s) = h.repo.load_snapshot(id) {
            return Ok(s);
        }
    }
    bail!("Version {id} isn't available in any reachable head")
}

pub fn restore(t: &Target, id: &str, dest: &RestoreDest, remove_extras: bool, progress: Progress) -> Result<RestoreReport> {
    let snap = load_version(t, id)?;
    let (heads, _) = open_heads(t, false);
    let mut report = RestoreReport::default();

    if *dest == RestoreDest::Original && t.source.exists() {
        progress("Saving current state first", 0, 0);
        let b = backup(t, Some("Before restore"), &no_progress)
            .context("Couldn't save the current state before restoring, so nothing was changed")?;
        report.safety_snapshot = b.snapshot_id.or_else(|| latest_snapshot(&heads).map(|s| s.id));
    }

    let src_name = t.source.file_name().map(|n| n.to_os_string()).unwrap_or_else(|| "restored".into());
    let root = match dest {
        RestoreDest::Original => t.source.clone(),
        RestoreDest::Folder(p) => p.join(&src_name),
    };
    report.restored_to = root.clone();

    let total = snap.total_size();
    let done = AtomicU64::new(0);
    let results: Vec<Result<bool, (String, String)>> = snap
        .entries
        .par_iter()
        .map(|e| {
            let path = match snap.kind {
                SourceKind::File => root.clone(),
                SourceKind::Dir => root.join(e.path.replace('/', "\\")),
            };
            let r = restore_entry(&heads, e, &path).map_err(|err| (e.path.clone(), format!("{err:#}")));
            let d = done.fetch_add(e.size, Ordering::Relaxed) + e.size;
            progress("Restoring", d, total);
            r
        })
        .collect();
    for r in results {
        match r {
            Ok(true) => report.files_written += 1,
            Ok(false) => report.files_unchanged += 1,
            Err(e) => report.errors.push(e),
        }
    }

    if snap.kind == SourceKind::Dir {
        for d in &snap.empty_dirs {
            let _ = fs::create_dir_all(root.join(d.replace('/', "\\")));
        }
        if *dest == RestoreDest::Original && remove_extras {
            let excludes = build_excludes(&t.excludes)?;
            let keep: HashSet<&str> = snap.entries.iter().map(|e| e.path.as_str()).collect();
            if let Ok((_, now)) = scan::scan(&root, &excludes, &t.replicas) {
                for f in now.files.iter().filter(|f| !keep.contains(f.rel.as_str())) {
                    match fs::remove_file(&f.abs) {
                        Ok(()) => report.files_removed += 1,
                        Err(e) => report.errors.push((f.rel.clone(), e.to_string())),
                    }
                }
                remove_empty_dirs(&root, &snap.empty_dirs);
            }
        }
    }
    // Record the restored state as the newest version, so history reads
    // naturally and the source isn't reported as out of date.
    if *dest == RestoreDest::Original && report.errors.is_empty() {
        let when = snap.created.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M");
        let _ = backup(t, Some(&format!("Restored from {when}")), &no_progress);
    }
    Ok(report)
}

/// Write one file from the first head holding an intact copy.
/// Returns `false` if the destination already matched.
fn restore_entry(heads: &[Head], e: &Entry, path: &Path) -> Result<bool> {
    if let Ok(md) = fs::metadata(path)
        && md.is_file() && md.len() == e.size {
            let same_time = md.modified().map(scan::mtime_ns).ok() == Some(e.mtime_ns);
            if same_time && crate::repo::hash_file(path).map(|h| h == e.hash).unwrap_or(false) {
                return Ok(false);
            }
        }
    let dir = path.parent().context("bad destination")?;
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.fk-restore",
        path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
    ));
    let mut last = anyhow!("no head holds this file");
    for h in heads {
        if !h.repo.has_object(&e.hash, e.size) {
            continue;
        }
        match copy_hashing(&h.repo.object_path(&e.hash), &tmp) {
            Ok((got, _)) if got == e.hash => {
                if let Ok(md) = fs::metadata(path) {
                    let mut p = md.permissions();
                    #[allow(clippy::permissions_set_readonly_false)]
                    p.set_readonly(false);
                    let _ = fs::set_permissions(path, p);
                }
                fs::rename(&tmp, path).with_context(|| format!("replace {}", path.display()))?;
                let f = fs::File::options().write(true).open(path)?;
                f.set_modified(system_time(e.mtime_ns))?;
                return Ok(true);
            }
            Ok(_) => last = anyhow!("copy in {} is damaged", h.root.display()),
            Err(err) => last = err,
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(last)
}

fn remove_empty_dirs(root: &Path, keep: &[String]) {
    fn walk(dir: &Path, root: &Path, keep: &HashSet<String>) -> bool {
        let Ok(rd) = fs::read_dir(dir) else { return false };
        let mut empty = true;
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().map(|t| t.is_dir() && !t.is_symlink()).unwrap_or(false) {
                if !walk(&p, root, keep) {
                    empty = false;
                }
            } else {
                empty = false;
            }
        }
        let rel = dir.strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        if empty && dir != root && !keep.contains(&rel) {
            return fs::remove_dir(dir).is_ok();
        }
        false
    }
    let keep: HashSet<String> = keep.iter().cloned().collect();
    walk(root, root, &keep);
}

// ----------------------------------------------------------------- misc ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionInfo {
    pub id: String,
    pub created: DateTime<Utc>,
    pub files: usize,
    pub size: u64,
    pub note: Option<String>,
    pub pinned: bool,
    /// How many heads hold this version.
    pub heads: usize,
}

/// Every version known in any reachable head, newest first.
pub fn versions(t: &Target) -> Vec<VersionInfo> {
    let (heads, _) = open_heads(t, false);
    let mut map: BTreeMap<String, VersionInfo> = BTreeMap::new();
    for h in &heads {
        let Ok(scan) = h.repo.scan_snapshots() else { continue };
        for s in scan.good {
            map.entry(s.id.clone())
                .and_modify(|v| {
                    v.heads += 1;
                    v.pinned |= s.pinned;
                })
                .or_insert(VersionInfo {
                    id: s.id.clone(),
                    created: s.created,
                    files: s.entries.len(),
                    size: s.total_size(),
                    note: s.note.clone(),
                    pinned: s.pinned,
                    heads: 1,
                });
        }
    }
    map.into_values().rev().collect()
}

/// Pin (keep forever) or unpin a version in every head.
pub fn set_pinned(t: &Target, id: &str, pinned: bool) -> Result<()> {
    let (heads, _) = open_heads(t, false);
    let mut any = false;
    for h in &heads {
        if let Ok(mut s) = h.repo.load_snapshot(id) {
            s.pinned = pinned;
            h.repo.write_snapshot(&s)?;
            any = true;
        }
    }
    if !any {
        bail!("Version {id} not found");
    }
    Ok(())
}

/// Delete a target's vaults from every reachable head (to the Recycle Bin
/// when `recycle`, otherwise permanently).
pub fn delete_vaults(t: &Target, recycle: bool) -> Result<usize> {
    let mut n = 0;
    for root in &t.replicas {
        let dir = t.repo_dir(root);
        if !dir.join("hydra.json").is_file() {
            continue;
        }
        // Objects are read-only; the Recycle Bin copes, remove_dir_all doesn't.
        if recycle {
            fk_core::recycle::move_to_recycle_bin(&[&dir])?;
        } else {
            clear_readonly(&dir);
            fs::remove_dir_all(&dir)?;
        }
        n += 1;
    }
    Ok(n)
}

fn clear_readonly(dir: &Path) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(md) = fs::metadata(&p) {
                let mut perm = md.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                perm.set_readonly(false);
                let _ = fs::set_permissions(&p, perm);
            }
        }
    }
}
