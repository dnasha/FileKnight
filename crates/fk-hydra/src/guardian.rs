//! The guardian: runs scheduled and on-change backups plus periodic deep
//! checks with automatic healing.
//!
//! Exactly one guardian runs per user, enforced with a lock file. Normally it
//! is the background `fileknight --agent` process; if background mode is off,
//! the app hosts it while open.

use crate::config::{HydraConfig, Target, Trigger};
use crate::engine::{self, Health};
use crate::ops;
use crate::state::State;
use chrono::Utc;
use fk_core::{lock::FileLock, paths};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Retry a failed backup after this long rather than on every tick.
const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);
const TICK: Duration = Duration::from_millis(1000);

pub fn lock_path() -> PathBuf {
    paths::locks_dir().join("guardian.lock")
}

/// Is a guardian running anywhere for this user?
pub fn is_running() -> bool {
    FileLock::is_held(&lock_path())
}

/// Ask the running background guardian to exit.
pub fn request_stop() {
    let _ = std::fs::write(stop_file(), b"stop");
}

/// Marks the background guardian as stopped by the user (tray "Exit"): the
/// app won't restart it until the user starts it again or signs in anew.
fn paused_file() -> PathBuf {
    paths::control_dir().join("guardian-paused")
}

pub fn pause() {
    let _ = fk_core::fsutil::atomic_write(&paused_file(), b"paused");
}

pub fn resume() {
    let _ = std::fs::remove_file(paused_file());
}

pub fn is_paused() -> bool {
    paused_file().exists()
}

fn stop_file() -> PathBuf {
    paths::control_dir().join("stop-guardian")
}

#[derive(Default)]
struct Runtime {
    /// Last filesystem event per target (on-change mode).
    dirty: HashMap<String, Instant>,
    /// Earliest time we may retry after a failure.
    retry_at: HashMap<String, Instant>,
    /// The report time we last tried to heal, so one report triggers one heal.
    healed_report: HashMap<String, chrono::DateTime<Utc>>,
}

pub struct Guardian {
    stop: Arc<AtomicBool>,
    /// Exit when no enabled targets remain (background process behaviour).
    exit_when_idle: bool,
}

impl Guardian {
    pub fn new(stop: Arc<AtomicBool>, exit_when_idle: bool) -> Guardian {
        Guardian { stop, exit_when_idle }
    }

    /// Run until stopped. Returns immediately if another guardian holds the lock.
    pub fn run(self) {
        let Ok(Some(_lock)) = FileLock::try_acquire(&lock_path()) else {
            tracing::info!("another guardian is already running");
            return;
        };
        let _ = std::fs::remove_file(stop_file());
        tracing::info!("guardian on watch");

        let rt = Arc::new(Mutex::new(Runtime::default()));
        let running: Arc<Mutex<HashSet<String>>> = Arc::default();
        let mut config = HydraConfig::load().unwrap_or_default();
        let mut cfg_stamp = stamp(&HydraConfig::path());
        let mut watchers = build_watchers(&config, &rt);
        // On start, treat on-change targets as dirty so changes made while
        // nobody was watching are caught (an unchanged source costs nothing).
        mark_all_dirty(&config, &rt);
        let mut idle_since: Option<Instant> = None;

        while !self.stop.load(Ordering::Relaxed) {
            if stop_file().exists() {
                let _ = std::fs::remove_file(stop_file());
                break;
            }
            let s = stamp(&HydraConfig::path());
            if s != cfg_stamp {
                cfg_stamp = s;
                if let Ok(c) = HydraConfig::load() {
                    config = c;
                    watchers = build_watchers(&config, &rt);
                    mark_all_dirty(&config, &rt);
                }
            }
            if self.exit_when_idle {
                if config.has_enabled_targets() {
                    idle_since = None;
                } else if idle_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(10) {
                    break;
                }
            }

            let state = State::load();
            for t in config.targets.iter().filter(|t| t.enabled) {
                if running.lock().unwrap().contains(&t.id) || ops::is_busy(t) {
                    continue;
                }
                let job = next_job(t, &config, &state, &rt);
                if let Some(job) = job {
                    running.lock().unwrap().insert(t.id.clone());
                    let (t, running, rt, auto_heal) = (t.clone(), running.clone(), rt.clone(), config.settings.auto_heal);
                    std::thread::spawn(move || {
                        run_job(&t, job, auto_heal, &rt);
                        running.lock().unwrap().remove(&t.id);
                    });
                }
            }
            std::thread::sleep(TICK);
        }
        drop(watchers);
        // Let in-flight jobs finish so no vault is left half-written.
        let deadline = Instant::now() + Duration::from_secs(120);
        while !running.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(200));
        }
        tracing::info!("guardian stands down");
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Job {
    Backup,
    DeepCheck,
    Heal,
}

fn next_job(t: &Target, config: &HydraConfig, state: &State, rt: &Arc<Mutex<Runtime>>) -> Option<Job> {
    let now = Instant::now();
    let mut r = rt.lock().unwrap();
    if r.retry_at.get(&t.id).is_some_and(|at| now < *at) {
        return None;
    }
    let ts = state.target(&t.id);
    let since_backup = ts
        .last_backup
        .map(|at| (Utc::now() - at).to_std().unwrap_or_default())
        .unwrap_or(Duration::MAX);

    let backup_due = match &t.trigger {
        Trigger::Interval { minutes } => since_backup >= Duration::from_secs(*minutes as u64 * 60),
        Trigger::OnChange { quiet_seconds, min_interval_minutes } => match r.dirty.get(&t.id) {
            Some(last_event) => {
                now.duration_since(*last_event) >= Duration::from_secs(*quiet_seconds as u64)
                    && since_backup >= Duration::from_secs(*min_interval_minutes as u64 * 60)
            }
            None => ts.last_backup.is_none(),
        },
    };
    if backup_due {
        r.dirty.remove(&t.id);
        return Some(Job::Backup);
    }
    // A check (by anyone) found a wounded head: regrow it.
    if config.settings.auto_heal
        && let Some(rep) = &ts.report {
            let wounded = rep.heads.iter().any(|h| h.status == engine::HeadStatus::Wounded);
            if wounded && r.healed_report.get(&t.id) != Some(&rep.checked_at) {
                r.healed_report.insert(t.id.clone(), rep.checked_at);
                return Some(Job::Heal);
            }
        }
    let days = config.settings.deep_verify_days;
    if days > 0 && ts.last_backup.is_some() {
        let since_deep = ts
            .last_deep_check
            .map(|at| (Utc::now() - at).to_std().unwrap_or_default())
            .unwrap_or(Duration::MAX);
        if since_deep >= Duration::from_secs(days as u64 * 86_400) {
            return Some(Job::DeepCheck);
        }
    }
    None
}

fn run_job(t: &Target, job: Job, auto_heal: bool, rt: &Arc<Mutex<Runtime>>) {
    let ok = match job {
        Job::Backup => match ops::backup(t, None, &engine::no_progress) {
            Ok(r) => {
                // A head that failed (unplugged drive) gets healed once it returns.
                if !r.heads_failed.is_empty() {
                    tracing::warn!("{}: {}", t.name, r.summary());
                }
                true
            }
            Err(_) => false,
        },
        Job::Heal => ops::repair(t, &engine::no_progress).is_ok(),
        Job::DeepCheck => match ops::check(t, true, &engine::no_progress) {
            Ok(rep) => {
                let healable = rep.heads.iter().any(|h| h.status == engine::HeadStatus::Wounded);
                if auto_heal && healable && rep.health != Health::Offline {
                    let _ = ops::repair(t, &engine::no_progress);
                }
                true
            }
            Err(_) => false,
        },
    };
    if !ok {
        rt.lock().unwrap().retry_at.insert(t.id.clone(), Instant::now() + RETRY_AFTER);
    }
}

fn stamp(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn mark_all_dirty(config: &HydraConfig, rt: &Arc<Mutex<Runtime>>) {
    let mut r = rt.lock().unwrap();
    for t in &config.targets {
        if matches!(t.trigger, Trigger::OnChange { .. }) {
            r.dirty.entry(t.id.clone()).or_insert_with(Instant::now);
        }
    }
}

fn build_watchers(config: &HydraConfig, rt: &Arc<Mutex<Runtime>>) -> Vec<RecommendedWatcher> {
    let mut out = Vec::new();
    for t in config.targets.iter().filter(|t| t.enabled && matches!(t.trigger, Trigger::OnChange { .. })) {
        let id = t.id.clone();
        let rt = rt.clone();
        let source = t.source.clone();
        let is_file = source.is_file();
        let vaults: Vec<PathBuf> = t.replicas.iter().map(|r| fk_core::fsutil::normalize(r)).collect();
        let handler = move |res: notify::Result<notify::Event>| {
            let Ok(ev) = res else { return };
            if ev.kind.is_access() {
                return;
            }
            let relevant = ev.paths.iter().any(|p| {
                let n = fk_core::fsutil::normalize(p);
                if vaults.iter().any(|v| n.starts_with(v)) {
                    return false;
                }
                // For a single file we watch its folder; ignore siblings.
                !is_file || n == fk_core::fsutil::normalize(&source)
            });
            if relevant {
                rt.lock().unwrap().dirty.insert(id.clone(), Instant::now());
            }
        };
        let Ok(mut w) = notify::recommended_watcher(handler) else { continue };
        let (path, mode) = if is_file {
            (t.source.parent().map(Path::to_path_buf).unwrap_or_else(|| t.source.clone()), RecursiveMode::NonRecursive)
        } else {
            (t.source.clone(), RecursiveMode::Recursive)
        };
        if w.watch(&path, mode).is_ok() {
            out.push(w);
        } else {
            tracing::warn!("can't watch {}", path.display());
        }
    }
    out
}
