//! High-level operations used by the app, CLI and guardian alike: each takes
//! the target's cross-process lock and records its outcome in shared state.

use crate::config::Target;
use crate::engine::{self, BackupReport, HealthReport, Progress, RepairReport, RestoreDest, RestoreReport};
use crate::state::{Level, RunResult, State};
use anyhow::{bail, Result};
use chrono::Utc;
use fk_core::{lock::FileLock, paths};

fn lock(t: &Target) -> Result<FileLock> {
    match FileLock::try_acquire(&paths::locks_dir().join(format!("target-{}.lock", t.id)))? {
        Some(l) => Ok(l),
        None => bail!("'{}' is busy with another task right now", t.name),
    }
}

pub fn is_busy(t: &Target) -> bool {
    FileLock::is_held(&paths::locks_dir().join(format!("target-{}.lock", t.id)))
}

pub fn backup(t: &Target, note: Option<&str>, progress: Progress) -> Result<BackupReport> {
    let _l = lock(t)?;
    let res = engine::backup(t, note, progress);
    let now = Utc::now();
    let _ = State::update(|s| {
        let ts = s.targets.entry(t.id.clone()).or_default();
        match &res {
            Ok(r) => {
                ts.last_backup = Some(now);
                ts.last_backup_result = Some(RunResult { at: now, ok: r.heads_failed.is_empty(), summary: r.summary() });
                if r.snapshot_id.is_some() {
                    ts.last_snapshot = r.snapshot_id.clone();
                }
                // The new version supersedes an earlier "out of date" verdict.
                if let Some(rep) = ts.report.as_mut()
                    && (rep.health == engine::Health::Stale || rep.health == engine::Health::NeverBackedUp) {
                        rep.health = engine::Health::Healthy;
                        rep.source_changed = false;
                        rep.summary = "Backed up; copies verified when written".into();
                    }
                if r.snapshot_id.is_some() || !r.heads_failed.is_empty() || !r.skipped.is_empty() {
                    let lvl = if r.heads_failed.is_empty() && r.skipped.is_empty() { Level::Good } else { Level::Warn };
                    s.push_log(lvl, Some(&t.name), r.summary());
                }
            }
            Err(e) => {
                ts.last_backup_result = Some(RunResult { at: now, ok: false, summary: format!("{e:#}") });
                s.push_log(Level::Error, Some(&t.name), format!("Backup failed: {e:#}"));
            }
        }
    });
    res
}

pub fn check(t: &Target, deep: bool, progress: Progress) -> Result<HealthReport> {
    let _l = lock(t)?;
    let res = engine::check(t, deep, progress);
    record_check(t, &res);
    res
}

fn record_check(t: &Target, res: &Result<HealthReport>) {
    let _ = State::update(|s| {
        let ts = s.targets.entry(t.id.clone()).or_default();
        match res {
            Ok(r) => {
                ts.last_check = Some(r.checked_at);
                if r.deep {
                    ts.last_deep_check = Some(r.checked_at);
                }
                let changed = ts.report.as_ref().map(|o| o.health != r.health).unwrap_or(true);
                ts.report = Some(r.clone());
                if changed || r.health >= engine::Health::Degraded {
                    let lvl = match r.health {
                        engine::Health::Healthy => Level::Good,
                        engine::Health::Stale | engine::Health::NeverBackedUp => Level::Info,
                        engine::Health::Degraded | engine::Health::Offline => Level::Warn,
                        engine::Health::Critical => Level::Error,
                    };
                    let kind = if r.deep { "Deep check" } else { "Check" };
                    s.push_log(lvl, Some(&t.name), format!("{kind}: {}", r.summary));
                }
            }
            Err(e) => s.push_log(Level::Error, Some(&t.name), format!("Check failed: {e:#}")),
        }
    });
}

pub fn repair(t: &Target, progress: Progress) -> Result<RepairReport> {
    let _l = lock(t)?;
    let res = engine::repair(t, progress);
    match &res {
        Ok(r) => {
            let lvl = if r.unrecoverable.is_empty() { Level::Good } else { Level::Error };
            State::log(lvl, Some(&t.name), format!("Healing: {}", r.summary()));
            // Refresh the verdict so the UI reflects the healed state.
            let after = engine::check(t, false, &engine::no_progress);
            record_check(t, &after);
        }
        Err(e) => State::log(Level::Error, Some(&t.name), format!("Healing failed: {e:#}")),
    }
    res
}

pub fn restore(t: &Target, id: &str, dest: &RestoreDest, remove_extras: bool, progress: Progress) -> Result<RestoreReport> {
    let _l = lock(t)?;
    let res = engine::restore(t, id, dest, remove_extras, progress);
    match &res {
        Ok(r) => State::log(
            if r.errors.is_empty() { Level::Good } else { Level::Warn },
            Some(&t.name),
            format!(
                "Restored version {id} to {} ({} written, {} unchanged, {} removed{})",
                r.restored_to.display(),
                r.files_written,
                r.files_unchanged,
                r.files_removed,
                if r.errors.is_empty() { String::new() } else { format!(", {} error(s)", r.errors.len()) }
            ),
        ),
        Err(e) => State::log(Level::Error, Some(&t.name), format!("Restore failed: {e:#}")),
    }
    res
}
