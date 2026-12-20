//! # File Knight
//!
//! Finds space that is safe to reclaim (temporary files, caches, crash dumps,
//! old logs, update leftovers) plus folders the user names, and clears it,
//! to the Recycle Bin by default.
//!
//! Safety, in layers:
//! - rules only point at locations Windows or an app rebuilds on demand;
//! - expanded roots that are drive roots or top-level personal/system folders are refused;
//! - links and junctions are never followed;
//! - anything File Hydra protects is skipped;
//! - every file is re-checked (inside its root, still old enough, not in use) right before removal.

pub mod clean;
pub mod config;
pub mod rules;
pub mod safety;
pub mod scan;
pub mod tools;

pub use clean::{clean, CleanReport, Mode};
pub use config::{KnightConfig, KnightStats};
pub use rules::{CustomLocation, Group, Kind, Risk, Rule, Tool};
pub use scan::{scan_all, scan_rule, Context, Finding, Status};
