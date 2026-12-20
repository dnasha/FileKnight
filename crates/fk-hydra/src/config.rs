//! Hydra configuration: the list of tracked targets and global settings.
//!
//! Stored as human-editable TOML at `<data dir>\hydra.toml`.

use anyhow::{Context, Result};
use fk_core::{disks, fsutil, paths};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// When a target gets backed up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Trigger {
    /// Back up every `minutes`, if anything changed.
    Interval { minutes: u32 },
    /// Back up after changes, once the source has been quiet for
    /// `quiet_seconds`, and never more often than every `min_interval_minutes`.
    /// The quiet period protects apps that save constantly or in several steps.
    OnChange { quiet_seconds: u32, min_interval_minutes: u32 },
}

impl Default for Trigger {
    fn default() -> Self {
        Trigger::Interval { minutes: 60 }
    }
}

impl Trigger {
    pub fn describe(&self) -> String {
        match self {
            Trigger::Interval { minutes } => format!("every {}", fmt_minutes(*minutes)),
            Trigger::OnChange { quiet_seconds, min_interval_minutes } => format!(
                "on change (after {quiet_seconds}s quiet, at most every {})",
                fmt_minutes(*min_interval_minutes)
            ),
        }
    }
}

pub fn fmt_minutes(m: u32) -> String {
    match m {
        0 => "minute".into(),
        1 => "1 minute".into(),
        m if m % 1440 == 0 => format!("{} day(s)", m / 1440),
        m if m % 60 == 0 => format!("{} hour(s)", m / 60),
        m => format!("{m} minutes"),
    }
}

/// One file or folder that Hydra protects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub id: String,
    pub name: String,
    pub source: PathBuf,
    /// Vault roots. Each holds a full, independent copy (a "head").
    pub replicas: Vec<PathBuf>,
    /// Folder name used for this target inside each vault root. Fixed at
    /// creation so renaming the target never orphans its backups.
    pub repo_name: String,
    #[serde(default)]
    pub trigger: Trigger,
    /// How many versions to keep (pinned versions are kept in addition).
    pub history_depth: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Glob patterns (relative to the source folder) to skip, e.g. `*.tmp`.
    #[serde(default)]
    pub excludes: Vec<String>,
}

fn yes() -> bool {
    true
}

impl Target {
    pub fn new(name: &str, source: PathBuf, replicas: Vec<PathBuf>, settings: &Settings) -> Target {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let repo_name = format!("{}-{}", slug(name), &id[..8]);
        Target {
            id,
            name: name.to_string(),
            source,
            replicas,
            repo_name,
            trigger: Trigger::Interval { minutes: settings.default_interval_minutes },
            history_depth: settings.default_history_depth,
            enabled: true,
            excludes: Vec::new(),
        }
    }

    /// The per-target repository directory inside a vault root.
    pub fn repo_dir(&self, replica_root: &Path) -> PathBuf {
        replica_root.join(&self.repo_name)
    }

    /// Hard errors that make the target unusable.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("Give the target a name.".into());
        }
        if self.replicas.is_empty() {
            return Err("Choose at least one backup location.".into());
        }
        if self.history_depth == 0 {
            return Err("Keep at least one version.".into());
        }
        for (i, r) in self.replicas.iter().enumerate() {
            if !r.is_absolute() {
                return Err(format!("Backup location '{}' must be a full path.", r.display()));
            }
            if fsutil::is_within(r, &self.source) {
                return Err(format!(
                    "Backup location '{}' is inside the folder being backed up.",
                    r.display()
                ));
            }
            if fsutil::is_within(&self.source, &self.repo_dir(r)) {
                return Err("The source is inside its own backup location.".into());
            }
            for other in &self.replicas[..i] {
                if fsutil::normalize(other) == fsutil::normalize(r) {
                    return Err(format!("'{}' is listed twice.", r.display()));
                }
            }
        }
        match &self.trigger {
            Trigger::Interval { minutes } if *minutes == 0 => {
                return Err("The interval must be at least 1 minute.".into());
            }
            _ => {}
        }
        if let Err(e) = build_excludes(&self.excludes) {
            return Err(format!("Bad exclude pattern: {e}"));
        }
        Ok(())
    }

    /// Soft problems worth telling the user about.
    pub fn warnings(&self) -> Vec<String> {
        let mut w = Vec::new();
        if !self.source.exists() {
            w.push(format!("Source '{}' does not exist right now.", self.source.display()));
        }
        if self.replicas.len() < 2 {
            w.push("Only one backup location: Hydra can't self-heal without a second head.".into());
        }
        for (i, a) in self.replicas.iter().enumerate() {
            if disks::same_physical_disk(a, &self.source) == Some(true) {
                w.push(format!(
                    "'{}' is on the same physical disk as the source; it won't survive a disk failure.",
                    a.display()
                ));
            }
            for b in &self.replicas[i + 1..] {
                if disks::same_physical_disk(a, b) == Some(true) {
                    w.push(format!(
                        "'{}' and '{}' share a physical disk.",
                        a.display(),
                        b.display()
                    ));
                }
            }
        }
        w
    }
}

pub fn build_excludes(patterns: &[String]) -> Result<globset::GlobSet> {
    let mut b = globset::GlobSetBuilder::new();
    for p in patterns.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        let p = p.replace('\\', "/");
        // A bare name like `cache` or `*.tmp` should match at any depth.
        let pat = if p.contains('/') { p } else { format!("**/{p}") };
        b.add(globset::GlobBuilder::new(&pat).case_insensitive(true).literal_separator(true).build()?);
        // ...and a matched directory excludes everything beneath it.
        b.add(globset::GlobBuilder::new(&format!("{pat}/**")).case_insensitive(true).build()?);
    }
    Ok(b.build()?)
}

fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    let s: String = s.chars().take(32).collect();
    if s.is_empty() { "target".into() } else { s }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub default_history_depth: u32,
    pub default_interval_minutes: u32,
    /// Re-hash every stored copy this often to catch silent corruption.
    pub deep_verify_days: u32,
    /// Repair damaged heads automatically after a check finds problems.
    pub auto_heal: bool,
    /// Keep a background guardian running (and start it at login) while
    /// there is anything to protect.
    pub background: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            default_history_depth: 10,
            default_interval_minutes: 60,
            deep_verify_days: 7,
            auto_heal: true,
            background: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HydraConfig {
    #[serde(default)]
    pub settings: Settings,
    #[serde(default, rename = "target")]
    pub targets: Vec<Target>,
}

impl HydraConfig {
    pub fn path() -> PathBuf {
        paths::data_dir().join("hydra.toml")
    }

    pub fn load() -> Result<HydraConfig> {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &Path) -> Result<HydraConfig> {
        match std::fs::read_to_string(path) {
            Ok(s) => toml::from_str(&s).with_context(|| format!("parse {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HydraConfig::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        let text = format!(
            "# FileKnight - File Hydra configuration.\n# Safe to edit by hand while FileKnight is closed.\n\n{}",
            toml::to_string_pretty(self)?
        );
        fsutil::atomic_write(path, text.as_bytes())
    }

    pub fn target(&self, id: &str) -> Option<&Target> {
        self.targets.iter().find(|t| t.id == id)
    }

    /// Find by id, id prefix, or case-insensitive name.
    pub fn find(&self, key: &str) -> Option<&Target> {
        self.targets
            .iter()
            .find(|t| t.id == key)
            .or_else(|| self.targets.iter().find(|t| t.name.eq_ignore_ascii_case(key)))
            .or_else(|| self.targets.iter().find(|t| key.len() >= 4 && t.id.starts_with(key)))
    }

    pub fn has_enabled_targets(&self) -> bool {
        self.targets.iter().any(|t| t.enabled)
    }
}

/// Suggest two vault roots for a new target, preferring physical disks other
/// than the source's, then the ones with the most free space.
pub fn suggest_replicas(source: &Path) -> Vec<PathBuf> {
    let src_disk = disks::physical_disk_of(source);
    let src_root = disks::volume_root(source).map(|r| fsutil::normalize(&r));
    let mut vols: Vec<_> = disks::list_volumes()
        .into_iter()
        .filter(|v| matches!(v.kind, disks::VolumeKind::Fixed | disks::VolumeKind::Removable))
        .filter(|v| v.free > 512 * 1024 * 1024)
        .collect();
    // Other disks first, fixed before removable, then most free space.
    vols.sort_by_key(|v| {
        let same = v.physical_disk.is_some() && v.physical_disk == src_disk
            || Some(fsutil::normalize(&v.root)) == src_root;
        (same, v.kind != disks::VolumeKind::Fixed, std::cmp::Reverse(v.free))
    });

    let mut out: Vec<PathBuf> = Vec::new();
    let mut used_disks = Vec::new();
    for v in &vols {
        if out.len() == 2 {
            break;
        }
        let same_as_src = v.physical_disk.is_some() && v.physical_disk == src_disk
            || Some(fsutil::normalize(&v.root)) == src_root;
        if same_as_src {
            continue;
        }
        if v.physical_disk.is_some() && used_disks.contains(&v.physical_disk) {
            continue;
        }
        used_disks.push(v.physical_disk);
        out.push(v.root.join("FileKnight Hydra"));
    }
    // Not enough separate disks: fall back to the per-user vault, then a
    // second folder on the system drive. Still guards against deletion and
    // corruption, just not against the disk dying.
    let local = paths::local_vault_root();
    if out.len() < 2 && !out.iter().any(|p| fsutil::normalize(p) == fsutil::normalize(&local)) {
        out.push(local);
    }
    if out.len() < 2 {
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        out.push(PathBuf::from(format!("{sys}\\FileKnight Hydra")));
    }
    out.retain(|r| !fsutil::is_within(r, source));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slug("Elden Ring Saves!"), "elden-ring-saves");
        assert_eq!(slug("???"), "target");
    }

    #[test]
    fn excludes_match_any_depth() {
        let g = build_excludes(&["*.tmp".into(), "cache".into(), "logs/old".into()]).unwrap();
        assert!(g.is_match("a.tmp"));
        assert!(g.is_match("x/y/a.TMP"));
        assert!(g.is_match("cache"));
        assert!(g.is_match("x/cache/file.bin"));
        assert!(g.is_match("logs/old/1.txt"));
        assert!(!g.is_match("logs/new/1.txt"));
        assert!(!g.is_match("save.dat"));
    }

    #[test]
    fn validate_rejects_replica_inside_source() {
        let s = Settings::default();
        let t = Target::new("x", "C:/games/save".into(), vec!["C:/games/save/bk".into()], &s);
        assert!(t.validate().is_err());
        let t = Target::new("x", "C:/games/save".into(), vec!["D:/bk".into(), "D:/bk".into()], &s);
        assert!(t.validate().is_err());
        let t = Target::new("x", "C:/games/save".into(), vec!["D:/bk".into(), "E:/bk".into()], &s);
        assert!(t.validate().is_ok());
    }

    #[test]
    fn roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("h.toml");
        let mut c = HydraConfig::default();
        let mut t = Target::new("Save", "C:/s".into(), vec!["D:/a".into()], &c.settings);
        t.trigger = Trigger::OnChange { quiet_seconds: 30, min_interval_minutes: 10 };
        c.targets.push(t);
        c.save_to(&p).unwrap();
        assert_eq!(HydraConfig::load_from(&p).unwrap(), c);
    }
}
