//! Hand-offs to Windows' own cleanup tools.

use crate::rules::Tool;
use anyhow::Result;
use fk_core::elevation::{run_elevated, shell_open};
use std::path::Path;

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::DiskCleanup => "Disk Cleanup",
            Tool::DiskCleanupSystem => "Disk Cleanup (system files)",
            Tool::StorageSense => "Storage Sense settings",
            Tool::ComponentCleanup => "Clean up component store",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Tool::DiskCleanup => "Windows' classic cleaner for your account.",
            Tool::DiskCleanupSystem => "Includes old Windows installations and update leftovers. Asks for administrator rights.",
            Tool::StorageSense => "Let Windows clean temporary files on a schedule.",
            Tool::ComponentCleanup => "Removes superseded Windows components (DISM). Asks for administrator rights; takes a while.",
        }
    }

    pub fn run(self) -> Result<()> {
        match self {
            Tool::DiskCleanup => shell_open("cleanmgr.exe"),
            Tool::DiskCleanupSystem => {
                let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
                run_elevated(Path::new("cleanmgr.exe"), &format!("/d {drive}"))
            }
            Tool::StorageSense => shell_open("ms-settings:storagesense"),
            Tool::ComponentCleanup => run_elevated(
                Path::new("cmd.exe"),
                "/k DISM /Online /Cleanup-Image /StartComponentCleanup",
            ),
        }
    }

    pub fn all() -> [Tool; 4] {
        [Tool::DiskCleanup, Tool::DiskCleanupSystem, Tool::StorageSense, Tool::ComponentCleanup]
    }
}
