//! Shared foundations for FileKnight.
//!
//! Everything here is component-agnostic: Hydra uses it today and Knight will
//! reuse the same disk, recycle-bin and path helpers.

pub mod autostart;
pub mod disks;
pub mod elevation;
pub mod fsutil;
pub mod lock;
pub mod paths;
pub mod process;
pub mod recycle;

#[cfg(windows)]
pub mod win;

pub use fsutil::human_bytes;
