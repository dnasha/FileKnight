//! `fkcli` — FileKnight from the command line.

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use fk_hydra::engine::{self, Progress};
use fk_hydra::{ops, HydraConfig, RestoreDest, Target, Trigger};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "fkcli", version, about = "FileKnight command-line tools")]
struct Cli {
    /// Use this data folder instead of %APPDATA%\FileKnight.
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// File Hydra: multi-head versioned backups.
    #[command(subcommand)]
    Hydra(Hydra),
    /// File Knight: find and clear space that is safe to reclaim.
    #[command(subcommand)]
    Knight(Knight),
}

#[derive(Subcommand)]
enum Knight {
    /// Measure every cleanup area (changes nothing).
    Scan {
        /// Also list the biggest items in each area.
        #[arg(long)]
        details: bool,
    },
    /// Clean areas by id (see `scan`), or the default selection with --selected.
    Clean {
        ids: Vec<String>,
        #[arg(long)]
        selected: bool,
        /// Delete immediately instead of using the Recycle Bin.
        #[arg(long)]
        permanent: bool,
        /// Actually do it (otherwise just show what would happen).
        #[arg(long)]
        yes: bool,
    },
    /// Add a folder of your own to keep clear.
    Add {
        path: PathBuf,
        #[arg(long)]
        name: Option<String>,
        /// Only files older than N days.
        #[arg(long, default_value_t = 0)]
        older_than: u32,
        /// File-name patterns, e.g. --only "*.log"
        #[arg(long)]
        only: Vec<String>,
    },
}

#[derive(Subcommand)]
enum Hydra {
    /// List tracked targets.
    List,
    /// Start tracking a file or folder.
    Add {
        source: PathBuf,
        #[arg(long)]
        name: Option<String>,
        /// Backup location (repeat for more heads). Defaults to two suggested locations.
        #[arg(long = "head")]
        heads: Vec<PathBuf>,
        /// Back up every N minutes.
        #[arg(long, conflicts_with = "on_change")]
        every: Option<u32>,
        /// Back up after changes once quiet for N seconds.
        #[arg(long)]
        on_change: Option<u32>,
        #[arg(long)]
        keep: Option<u32>,
    },
    /// Stop tracking (backups are kept).
    Remove { target: String },
    /// Back up now.
    Backup { target: String },
    /// Check heads; --deep re-hashes every stored copy.
    Check {
        target: String,
        #[arg(long)]
        deep: bool,
    },
    /// Regrow damaged or missing copies from healthy heads.
    Heal { target: String },
    /// List versions.
    Versions { target: String },
    /// Restore a version (in place, or into --to <folder>).
    Restore {
        target: String,
        version: String,
        #[arg(long)]
        to: Option<PathBuf>,
        /// When restoring in place, keep files that weren't in the version.
        #[arg(long)]
        keep_extras: bool,
    },
    /// Run the guardian in the foreground until Ctrl+C.
    Guard,
}

fn progress(stage: &str, done: u64, total: u64) {
    if total > 0 {
        eprint!("\r{stage}: {:>3}%   ", done * 100 / total.max(1));
    }
}
const P: Progress = &progress;

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(d) = cli.data_dir {
        fk_core::paths::set_data_dir_override(d);
    }
    let cmd = match cli.cmd {
        Cmd::Hydra(c) => c,
        Cmd::Knight(k) => return knight(k),
    };
    let mut cfg = HydraConfig::load()?;
    let find = |cfg: &HydraConfig, key: &str| -> Result<Target> {
        cfg.find(key).cloned().with_context(|| format!("no target named '{key}' (see `fkcli hydra list`)"))
    };
    match cmd {
        Hydra::List => {
            let state = fk_hydra::state::State::load();
            if cfg.targets.is_empty() {
                println!("Nothing tracked yet. Try: fkcli hydra add <path>");
            }
            for t in &cfg.targets {
                let ts = state.target(&t.id);
                let health = ts.report.as_ref().map(|r| r.health.label()).unwrap_or("not checked");
                let last = ts.last_backup.map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string());
                println!("{}  {}  [{}]{}", &t.id[..8], t.name, health, if t.enabled { "" } else { " (paused)" });
                println!("    source: {}", t.source.display());
                for h in &t.replicas {
                    println!("    head:   {}", h.display());
                }
                println!("    {}, keeps {}, last backup: {}", t.trigger.describe(), t.history_depth, last.as_deref().unwrap_or("never"));
            }
        }
        Hydra::Add { source, name, heads, every, on_change, keep } => {
            let source = std::path::absolute(&source)?;
            if !source.exists() {
                bail!("{} doesn't exist", source.display());
            }
            let name = name.unwrap_or_else(|| source.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or("target".into()));
            let heads = if heads.is_empty() { fk_hydra::config::suggest_replicas(&source) } else { heads.iter().map(std::path::absolute).collect::<Result<_, _>>()? };
            let mut t = Target::new(&name, source, heads, &cfg.settings);
            if let Some(m) = every {
                t.trigger = Trigger::Interval { minutes: m };
            }
            if let Some(q) = on_change {
                t.trigger = Trigger::OnChange { quiet_seconds: q, min_interval_minutes: 5 };
            }
            if let Some(k) = keep {
                t.history_depth = k;
            }
            t.validate().map_err(anyhow::Error::msg)?;
            for w in t.warnings() {
                eprintln!("warning: {w}");
            }
            cfg.targets.push(t.clone());
            cfg.save()?;
            println!("Tracking '{}' ({}) with {} head(s).", t.name, &t.id[..8], t.replicas.len());
        }
        Hydra::Remove { target } => {
            let t = find(&cfg, &target)?;
            cfg.targets.retain(|x| x.id != t.id);
            cfg.save()?;
            println!("No longer tracking '{}'. Backups were left in place.", t.name);
        }
        Hydra::Backup { target } => {
            let r = ops::backup(&find(&cfg, &target)?, None, P)?;
            eprintln!();
            println!("{}", r.summary());
            for (p, e) in &r.heads_failed {
                println!("  head {}: {e}", p.display());
            }
            for (f, e) in &r.skipped {
                println!("  skipped {f}: {e}");
            }
        }
        Hydra::Check { target, deep } => {
            let r = ops::check(&find(&cfg, &target)?, deep, P)?;
            eprintln!();
            println!("{}: {}", r.health.label(), r.summary);
            for h in &r.heads {
                println!("  {:?}  {}  {}", h.status, h.root.display(), h.detail);
            }
            if r.health == fk_hydra::Health::Critical {
                std::process::exit(2);
            }
        }
        Hydra::Heal { target } => {
            let r = ops::repair(&find(&cfg, &target)?, P)?;
            eprintln!();
            println!("{}", r.summary());
        }
        Hydra::Versions { target } => {
            let t = find(&cfg, &target)?;
            for v in engine::versions(&t) {
                println!(
                    "{}  {}  {:>5} files  {:>10}  {}/{} heads{}{}",
                    v.id,
                    v.created.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S"),
                    v.files,
                    fk_core::human_bytes(v.size),
                    v.heads,
                    t.replicas.len(),
                    if v.pinned { "  pinned" } else { "" },
                    v.note.map(|n| format!("  ({n})")).unwrap_or_default()
                );
            }
        }
        Hydra::Restore { target, version, to, keep_extras } => {
            let t = find(&cfg, &target)?;
            let id = engine::versions(&t)
                .into_iter()
                .find(|v| v.id == version || v.id.starts_with(&version))
                .map(|v| v.id)
                .with_context(|| format!("no version '{version}'"))?;
            let dest = match to {
                Some(p) => RestoreDest::Folder(p),
                None => RestoreDest::Original,
            };
            let r = ops::restore(&t, &id, &dest, !keep_extras, P)?;
            eprintln!();
            println!(
                "Restored to {}: {} written, {} unchanged, {} removed",
                r.restored_to.display(),
                r.files_written,
                r.files_unchanged,
                r.files_removed
            );
            for (f, e) in &r.errors {
                println!("  error {f}: {e}");
            }
        }
        Hydra::Guard => {
            println!("Guarding (Ctrl+C to stop)…");
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            fk_hydra::guardian::Guardian::new(stop, false).run();
        }
    }
    Ok(())
}

/// Everything File Hydra protects, so the Knight never touches it.
fn hydra_protected() -> Vec<PathBuf> {
    let cfg = HydraConfig::load().unwrap_or_default();
    cfg.targets.iter().flat_map(|t| std::iter::once(t.source.clone()).chain(t.replicas.iter().cloned())).collect()
}

fn knight(cmd: Knight) -> Result<()> {
    use fk_knight::{KnightConfig, Status};
    let h = fk_core::human_bytes;
    let mut cfg = KnightConfig::load()?;
    match cmd {
        Knight::Add { path, name, older_than, only } => {
            let path = std::path::absolute(&path)?;
            fk_knight::safety::validate_custom(&path, &hydra_protected()).map_err(anyhow::Error::msg)?;
            let name = name.unwrap_or_else(|| path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or("Folder".into()));
            let mut loc = fk_knight::CustomLocation::new(&name, path);
            loc.min_age_days = older_than;
            loc.patterns = only;
            println!("Added '{}' ({}).", loc.name, loc.id);
            cfg.custom.push(loc);
            cfg.save()?;
        }
        Knight::Scan { details } => {
            let ctx = fk_knight::Context::current(hydra_protected());
            let found = fk_knight::scan_all(&cfg.rules(), &ctx, &|d, t, _| eprint!("\rScanning {d}/{t}   "));
            eprintln!();
            let mut total = 0;
            for f in found.iter().filter(|f| f.bytes > 0 || f.status != Status::Empty) {
                let mark = if cfg.is_selected(&f.rule) { "[x]" } else { "[ ]" };
                let note = match &f.status {
                    Status::Blocked(a) => format!("  (close {})", a.join(", ")),
                    Status::NeedsAdmin => "  (needs admin)".into(),
                    Status::Delegated => "  (via Disk Cleanup)".into(),
                    _ => String::new(),
                };
                println!("{mark} {:<24} {:>10}  {:>7} files  {:?}{note}", f.rule.id, h(f.bytes), f.files, f.rule.risk);
                if cfg.is_selected(&f.rule) && f.cleanable() {
                    total += f.bytes;
                }
                if details {
                    for b in f.blocks.iter().take(5) {
                        println!("      {:>10}  {}", h(b.bytes), b.path.display());
                    }
                }
            }
            println!("Selected areas can reclaim {}.", h(total));
        }
        Knight::Clean { ids, selected, permanent, yes } => {
            let ctx = fk_knight::Context::current(hydra_protected());
            let rules: Vec<_> = cfg.rules().into_iter().filter(|r| ids.contains(&r.id) || (selected && cfg.is_selected(r))).collect();
            if rules.is_empty() {
                bail!("name areas to clean (ids from `fkcli knight scan`) or pass --selected");
            }
            let found: Vec<_> = rules.iter().map(|r| fk_knight::scan_rule(r, &ctx)).collect();
            let targets: Vec<&fk_knight::Finding> = found.iter().filter(|f| f.cleanable()).collect();
            for f in &targets {
                println!("  {:<24} {:>10}  {} files", f.rule.id, h(f.bytes), f.files);
            }
            if !yes {
                println!("Dry run. Add --yes to clean{}.", if permanent { " permanently" } else { " (to the Recycle Bin)" });
                return Ok(());
            }
            let mode = if permanent { fk_knight::Mode::Permanent } else { fk_knight::Mode::RecycleBin };
            let r = fk_knight::clean(&targets, mode, &ctx, &|d, t, _| eprint!("\rCleaning {d}/{t}   "));
            eprintln!();
            let _ = fk_knight::KnightStats::record(r.bytes + r.bin_bytes, r.files);
            println!("{}", r.summary());
        }
    }
    Ok(())
}
