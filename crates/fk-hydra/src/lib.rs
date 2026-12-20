//! # File Hydra
//!
//! Keeps every tracked file or folder in two or more independent vaults
//! ("heads"), each holding a deduplicated history of versions. Hydra notices
//! when the source changed (out of date) and when a stored copy rots
//! (corrupt), and regrows a damaged head from a healthy one.

pub mod config;
pub mod engine;
pub mod guardian;
pub mod ops;
pub mod repo;
pub mod scan;
pub mod state;

pub use config::{HydraConfig, Settings, Target, Trigger};
pub use engine::{Health, HealthReport, HeadStatus, RestoreDest};
