//! Runtime state shared between the app and the background guardian:
//! last runs, last health report, and a short chronicle of events.

use crate::engine::HealthReport;
use anyhow::Result;
use chrono::{DateTime, Utc};
use fk_core::{fsutil, lock::FileLock, paths};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::Duration;

const LOG_CAP: usize = 300;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunResult {
    pub at: DateTime<Utc>,
    pub ok: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TargetState {
    /// Last time a backup finished (changed or not).
    pub last_backup: Option<DateTime<Utc>>,
    pub last_backup_result: Option<RunResult>,
    pub last_snapshot: Option<String>,
    pub last_check: Option<DateTime<Utc>>,
    pub last_deep_check: Option<DateTime<Utc>>,
    pub report: Option<HealthReport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Info,
    Good,
    Warn,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogLine {
    pub at: DateTime<Utc>,
    pub level: Level,
    pub target: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub targets: HashMap<String, TargetState>,
    #[serde(default)]
    pub log: VecDeque<LogLine>,
}

impl State {
    pub fn path() -> PathBuf {
        paths::data_dir().join("hydra-state.json")
    }

    pub fn load() -> State {
        std::fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn target(&self, id: &str) -> TargetState {
        self.targets.get(id).cloned().unwrap_or_default()
    }

    pub fn push_log(&mut self, level: Level, target: Option<&str>, message: impl Into<String>) {
        self.log.push_back(LogLine { at: Utc::now(), level, target: target.map(str::to_string), message: message.into() });
        while self.log.len() > LOG_CAP {
            self.log.pop_front();
        }
    }

    /// Read-modify-write under a cross-process lock.
    pub fn update(f: impl FnOnce(&mut State)) -> Result<()> {
        let _lock = FileLock::acquire_timeout(&paths::locks_dir().join("state.lock"), Duration::from_secs(5))?;
        let mut s = Self::load();
        f(&mut s);
        fsutil::atomic_write(&Self::path(), &serde_json::to_vec(&s)?)
    }

    pub fn log(level: Level, target: Option<&str>, message: impl Into<String>) {
        let message = message.into();
        tracing::info!(?level, ?target, "{message}");
        let _ = Self::update(|s| s.push_log(level, target, message));
    }
}
