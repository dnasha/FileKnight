//! Knight settings and lifetime tally.

use crate::rules::{builtin, CustomLocation, Rule};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use fk_core::{fsutil, paths};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KnightConfig {
    /// Send cleaned files to the Recycle Bin (default) instead of deleting.
    pub use_recycle_bin: bool,
    /// Rule id -> selected. Missing = the rule's default.
    pub selected: BTreeMap<String, bool>,
    #[serde(rename = "location")]
    pub custom: Vec<CustomLocation>,
}

impl Default for KnightConfig {
    fn default() -> Self {
        KnightConfig { use_recycle_bin: true, selected: BTreeMap::new(), custom: Vec::new() }
    }
}

impl KnightConfig {
    pub fn path() -> PathBuf {
        paths::data_dir().join("knight.toml")
    }

    pub fn load() -> Result<KnightConfig> {
        Self::load_from(&Self::path())
    }

    pub fn load_from(p: &Path) -> Result<KnightConfig> {
        match std::fs::read_to_string(p) {
            Ok(s) => toml::from_str(&s).with_context(|| format!("parse {}", p.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self) -> Result<()> {
        let text = format!("# FileKnight - File Knight configuration.\n\n{}", toml::to_string_pretty(self)?);
        fsutil::atomic_write(&Self::path(), text.as_bytes())
    }

    /// Built-in rules followed by the user's own locations.
    pub fn rules(&self) -> Vec<Rule> {
        let mut r = builtin();
        r.extend(self.custom.iter().map(|c| c.to_rule()));
        r
    }

    pub fn is_selected(&self, rule: &Rule) -> bool {
        self.selected.get(&rule.id).copied().unwrap_or_else(|| rule.default_selected())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KnightStats {
    pub lifetime_bytes: u64,
    pub lifetime_files: u64,
    pub cleanings: u64,
    pub last_clean: Option<DateTime<Utc>>,
}

impl KnightStats {
    pub fn path() -> PathBuf {
        paths::data_dir().join("knight-state.json")
    }

    pub fn load() -> KnightStats {
        std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn record(bytes: u64, files: u64) -> Result<KnightStats> {
        let mut s = Self::load();
        s.lifetime_bytes += bytes;
        s.lifetime_files += files;
        s.cleanings += 1;
        s.last_clean = Some(Utc::now());
        fsutil::atomic_write(&Self::path(), &serde_json::to_vec_pretty(&s)?)?;
        Ok(s)
    }
}
