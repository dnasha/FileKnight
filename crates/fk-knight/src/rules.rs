//! The Knight's map: places that are safe to clear, and why.
//!
//! Every rule names folders (or files) whose contents Windows or an app
//! recreates on demand. Nothing here holds user documents, settings or
//! anything that can't be rebuilt or re-downloaded.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    System,
    Graphics,
    Browsers,
    Apps,
    Developer,
    Custom,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::System => "Windows",
            Group::Graphics => "Graphics caches",
            Group::Browsers => "Browsers",
            Group::Apps => "Apps",
            Group::Developer => "Developer caches",
            Group::Custom => "Your locations",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    /// Rebuilt automatically; nothing is lost.
    Safe,
    /// Safe to remove, but has a cost worth knowing (re-downloads,
    /// can't roll back, permanent).
    Caution,
}

/// External Windows tools the Knight can call on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    DiskCleanup,
    DiskCleanupSystem,
    StorageSense,
    ComponentCleanup,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Delete matching files under the paths (the folders themselves stay).
    Files,
    /// Empty the Recycle Bin (permanent).
    RecycleBin,
    /// Only measured here; cleaned by a Windows tool (needs special rights).
    Delegated(Tool),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub group: Group,
    pub risk: Risk,
    pub description: String,
    /// Path specs: `%VAR%` expansion and `*`/`?` wildcards per segment.
    pub paths: Vec<String>,
    /// File-name globs to match; empty = every file.
    pub patterns: Vec<String>,
    /// Keep files modified or created more recently than this.
    pub min_age_days: u32,
    /// Look inside sub-folders.
    pub recursive: bool,
    pub needs_admin: bool,
    /// Skip while any of these programs run (they hold the cache open).
    pub close_apps: Vec<String>,
    pub kind: Kind,
}

impl Rule {
    /// Selected by default in the UI.
    pub fn default_selected(&self) -> bool {
        self.risk == Risk::Safe && self.kind == Kind::Files
    }
}

struct B(Rule);

impl B {
    fn new(id: &str, name: &str, group: Group, description: &str, paths: &[&str]) -> B {
        B(Rule {
            id: id.into(),
            name: name.into(),
            group,
            risk: Risk::Safe,
            description: description.into(),
            paths: paths.iter().map(|s| s.to_string()).collect(),
            patterns: vec![],
            min_age_days: 0,
            recursive: true,
            needs_admin: false,
            close_apps: vec![],
            kind: Kind::Files,
        })
    }
    fn caution(mut self) -> B {
        self.0.risk = Risk::Caution;
        self
    }
    fn admin(mut self) -> B {
        self.0.needs_admin = true;
        self
    }
    fn age(mut self, days: u32) -> B {
        self.0.min_age_days = days;
        self
    }
    fn only(mut self, patterns: &[&str]) -> B {
        self.0.patterns = patterns.iter().map(|s| s.to_string()).collect();
        self
    }
    fn flat(mut self) -> B {
        self.0.recursive = false;
        self
    }
    fn close(mut self, apps: &[&str]) -> B {
        self.0.close_apps = apps.iter().map(|s| s.to_string()).collect();
        self
    }
    fn kind(mut self, k: Kind) -> B {
        self.0.kind = k;
        self
    }
}

/// Chromium browsers keep caches per profile (`Default`, `Profile 1`, …).
fn chromium(base: &str) -> Vec<String> {
    let mut v: Vec<String> = ["Cache", "Code Cache", "GPUCache", "DawnCache", "DawnGraphiteCache", "DawnWebGPUCache"]
        .iter()
        .map(|c| format!(r"{base}\*\{c}"))
        .collect();
    v.push(format!(r"{base}\ShaderCache"));
    v.push(format!(r"{base}\GrShaderCache"));
    v.push(format!(r"{base}\GraphiteDawnCache"));
    v
}

fn with_paths(mut b: B, paths: Vec<String>) -> B {
    b.0.paths = paths;
    b
}

pub fn builtin() -> Vec<Rule> {
    use Group::*;
    let rules = vec![
        // ---------------------------------------------------------- Windows
        B::new("user-temp", "Your temporary files", System,
            "Leftovers apps were meant to delete. Files in use, and anything touched in the last day, are kept.",
            &[r"%TEMP%"]).age(1),
        B::new("windows-temp", "Windows temporary files", System,
            "System-wide temporary files. Files in use, and anything from the last day, are kept.",
            &[r"%SystemRoot%\Temp"]).age(1).admin(),
        B::new("error-reports", "Error reports", System,
            "Problem reports Windows has already sent, or will never send.",
            &[r"%LOCALAPPDATA%\Microsoft\Windows\WER\ReportArchive", r"%LOCALAPPDATA%\Microsoft\Windows\WER\ReportQueue", r"%LOCALAPPDATA%\Microsoft\Windows\WER\Temp"]),
        B::new("error-reports-system", "System error reports", System,
            "Problem reports collected for all users.",
            &[r"%ProgramData%\Microsoft\Windows\WER\ReportArchive", r"%ProgramData%\Microsoft\Windows\WER\ReportQueue", r"%ProgramData%\Microsoft\Windows\WER\Temp"]).admin(),
        B::new("app-crash-dumps", "App crash dumps", System,
            "Memory snapshots saved when apps crashed. Only useful to a developer debugging that crash.",
            &[r"%LOCALAPPDATA%\CrashDumps"]),
        B::new("system-crash-dumps", "System crash dumps", System,
            "Memory snapshots from blue screens and driver hiccups. Keep them only if you're troubleshooting crashes.",
            &[r"%SystemRoot%\Minidump", r"%SystemRoot%\MEMORY.DMP", r"%SystemRoot%\LiveKernelReports"]).only(&["*.dmp"]).admin(),
        B::new("thumbnails", "Thumbnail & icon cache", System,
            "Picture previews and icons Explorer rebuilds as you browse. Files Explorer holds open are skipped.",
            &[r"%LOCALAPPDATA%\Microsoft\Windows\Explorer"]).only(&["thumbcache_*.db", "iconcache_*.db"]).flat(),
        B::new("inet-cache", "Web cache (legacy & app web views)", System,
            "Temporary internet files used by older apps and embedded web views.",
            &[r"%LOCALAPPDATA%\Microsoft\Windows\INetCache"]),
        B::new("delivery-optimization", "Delivery Optimization cache", System,
            "Update pieces kept to share with other PCs. Windows downloads again whatever it needs.",
            &[r"%SystemRoot%\ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache"]).admin(),
        B::new("update-downloads", "Windows Update downloads", System,
            "Update packages that were already installed. Anything still needed is downloaded again.",
            &[r"%SystemRoot%\SoftwareDistribution\Download"]).age(1).admin(),
        B::new("windows-logs", "Old Windows servicing logs", System,
            "Setup and servicing logs older than a week.",
            &[r"%SystemRoot%\Logs\CBS", r"%SystemRoot%\Logs\DISM", r"%SystemRoot%\Logs\WindowsUpdate"]).only(&["*.log", "*.cab", "*.etl"]).age(7).admin(),
        B::new("windows-old", "Previous Windows installation", System,
            "Kept after a Windows upgrade so you can go back. Removing it means you can no longer roll back. Windows protects these files, so Disk Cleanup removes them.",
            &[r"%SystemDrive%\Windows.old", r"%SystemDrive%\$Windows.~BT", r"%SystemDrive%\$Windows.~WS"]).caution().kind(Kind::Delegated(Tool::DiskCleanupSystem)),
        B::new("recycle-bin", "Recycle Bin", System,
            "Files you already deleted. Emptying it is permanent.",
            &[]).caution().kind(Kind::RecycleBin),

        // ---------------------------------------------------------- Graphics
        B::new("directx-shaders", "DirectX shader cache", Graphics,
            "Compiled shaders. Rebuilt automatically; a game may stutter briefly the first time it runs again.",
            &[r"%LOCALAPPDATA%\D3DSCache"]),
        B::new("nvidia-shaders", "NVIDIA shader cache", Graphics,
            "Compiled shaders from the NVIDIA driver. Rebuilt automatically.",
            &[r"%LOCALAPPDATA%\NVIDIA\DXCache", r"%LOCALAPPDATA%\NVIDIA\GLCache", r"%LOCALAPPDATA%\NVIDIA Corporation\NV_Cache", r"%ProgramData%\NVIDIA Corporation\NV_Cache"]),
        B::new("amd-shaders", "AMD shader cache", Graphics,
            "Compiled shaders from the AMD driver. Rebuilt automatically.",
            &[r"%LOCALAPPDATA%\AMD\DxCache", r"%LOCALAPPDATA%\AMD\DxcCache", r"%LOCALAPPDATA%\AMD\VkCache", r"%LOCALAPPDATA%\AMD\GLCache", r"%LOCALAPPDATA%\AMD\OglCache"]),
        B::new("intel-shaders", "Intel shader cache", Graphics,
            "Compiled shaders from the Intel driver. Rebuilt automatically.",
            &[r"%LOCALAPPDATA%\Intel\ShaderCache", r"%USERPROFILE%\AppData\LocalLow\Intel\ShaderCache"]),

        // ---------------------------------------------------------- Browsers
        with_paths(B::new("chrome-cache", "Google Chrome cache", Browsers,
            "Cached web pages, scripts and images. Logins, history and bookmarks are untouched. Close Chrome first.", &[]),
            chromium(r"%LOCALAPPDATA%\Google\Chrome\User Data")).close(&["chrome.exe"]),
        with_paths(B::new("edge-cache", "Microsoft Edge cache", Browsers,
            "Cached web pages, scripts and images. Logins, history and favourites are untouched. Close Edge first.", &[]),
            chromium(r"%LOCALAPPDATA%\Microsoft\Edge\User Data")).close(&["msedge.exe"]),
        with_paths(B::new("brave-cache", "Brave cache", Browsers,
            "Cached web pages, scripts and images. Logins, history and bookmarks are untouched. Close Brave first.", &[]),
            chromium(r"%LOCALAPPDATA%\BraveSoftware\Brave-Browser\User Data")).close(&["brave.exe"]),
        with_paths(B::new("vivaldi-cache", "Vivaldi cache", Browsers,
            "Cached web pages, scripts and images. Logins, history and bookmarks are untouched. Close Vivaldi first.", &[]),
            chromium(r"%LOCALAPPDATA%\Vivaldi\User Data")).close(&["vivaldi.exe"]),
        B::new("firefox-cache", "Firefox cache", Browsers,
            "Cached web pages, scripts and images. Logins, history and bookmarks are untouched. Close Firefox first.",
            &[r"%LOCALAPPDATA%\Mozilla\Firefox\Profiles\*\cache2", r"%LOCALAPPDATA%\Mozilla\Firefox\Profiles\*\startupCache", r"%LOCALAPPDATA%\Mozilla\Firefox\Profiles\*\jumpListCache"]).close(&["firefox.exe"]),

        // ---------------------------------------------------------- Apps
        B::new("discord-cache", "Discord cache", Apps,
            "Cached images and code. Messages live on Discord's servers. Close Discord first.",
            &[r"%APPDATA%\discord\Cache", r"%APPDATA%\discord\Code Cache", r"%APPDATA%\discord\GPUCache"]).close(&["discord.exe"]),
        B::new("vscode-cache", "Visual Studio Code cache & logs", Apps,
            "Compiled code cache, web cache and logs. Settings and extensions are untouched. Close VS Code first.",
            &[r"%APPDATA%\Code\Cache", r"%APPDATA%\Code\CachedData", r"%APPDATA%\Code\Code Cache", r"%APPDATA%\Code\GPUCache", r"%APPDATA%\Code\logs"]).close(&["code.exe"]),
        B::new("steam-web-cache", "Steam web cache", Apps,
            "Cached store and community pages. Games and saves are untouched. Close Steam first.",
            &[r"%LOCALAPPDATA%\Steam\htmlcache"]).close(&["steam.exe", "steamwebhelper.exe"]),
        B::new("teams-classic-cache", "Teams (classic) cache", Apps,
            "Cache of the old Teams app. Chats live in the cloud. Close Teams first.",
            &[r"%APPDATA%\Microsoft\Teams\Cache", r"%APPDATA%\Microsoft\Teams\Code Cache", r"%APPDATA%\Microsoft\Teams\GPUCache", r"%APPDATA%\Microsoft\Teams\Service Worker\CacheStorage"]).close(&["teams.exe"]),

        // ---------------------------------------------------------- Developer
        B::new("npm-cache", "npm cache", Developer,
            "Downloaded packages. Projects keep working; installs re-download what they need.",
            &[r"%LOCALAPPDATA%\npm-cache", r"%APPDATA%\npm-cache"]).caution(),
        B::new("yarn-cache", "Yarn cache", Developer,
            "Downloaded packages. Installs re-download what they need.",
            &[r"%LOCALAPPDATA%\Yarn\Cache"]).caution(),
        B::new("pnpm-store", "pnpm store", Developer,
            "Shared package store. Installs re-download what they need.",
            &[r"%LOCALAPPDATA%\pnpm\store", r"%LOCALAPPDATA%\pnpm-cache"]).caution(),
        B::new("pip-cache", "pip cache", Developer,
            "Downloaded Python packages and built wheels.",
            &[r"%LOCALAPPDATA%\pip\Cache"]).caution(),
        B::new("nuget-cache", "NuGet HTTP cache", Developer,
            "Downloaded package metadata and archives (your installed package folder is kept).",
            &[r"%LOCALAPPDATA%\NuGet\v3-cache", r"%LOCALAPPDATA%\NuGet\plugins-cache"]).caution(),
        B::new("cargo-cache", "Cargo registry cache", Developer,
            "Downloaded crate archives and their unpacked sources. Builds fetch them again (needs internet).",
            &[r"%USERPROFILE%\.cargo\registry\cache", r"%USERPROFILE%\.cargo\registry\src"]).caution(),
        B::new("go-build-cache", "Go build cache", Developer,
            "Compiled Go packages; rebuilt on the next build.",
            &[r"%LOCALAPPDATA%\go-build"]).caution(),
        B::new("gradle-cache", "Gradle caches", Developer,
            "Downloaded dependencies and build caches; the next build fetches them again.",
            &[r"%USERPROFILE%\.gradle\caches"]).caution().close(&["java.exe", "javaw.exe"]),
    ];
    rules.into_iter().map(|b| b.0).collect()
}

/// A folder the user asked the Knight to keep clear.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomLocation {
    pub id: String,
    pub name: String,
    pub path: std::path::PathBuf,
    /// File-name globs, e.g. `*.log`; empty = everything.
    #[serde(default)]
    pub patterns: Vec<String>,
    #[serde(default)]
    pub min_age_days: u32,
    #[serde(default = "yes")]
    pub recursive: bool,
}

fn yes() -> bool {
    true
}

impl CustomLocation {
    pub fn new(name: &str, path: std::path::PathBuf) -> CustomLocation {
        CustomLocation {
            id: format!("custom-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
            name: name.into(),
            path,
            patterns: vec![],
            min_age_days: 0,
            recursive: true,
        }
    }

    pub fn to_rule(&self) -> Rule {
        let mut desc = format!("Your location: {}", self.path.display());
        if !self.patterns.is_empty() {
            desc += &format!(" (only {})", self.patterns.join(", "));
        }
        if self.min_age_days > 0 {
            desc += &format!(", files older than {} day(s)", self.min_age_days);
        }
        Rule {
            id: self.id.clone(),
            name: self.name.clone(),
            group: Group::Custom,
            risk: Risk::Safe,
            description: desc,
            paths: vec![self.path.display().to_string()],
            patterns: self.patterns.clone(),
            min_age_days: self.min_age_days,
            recursive: self.recursive,
            needs_admin: false,
            close_apps: vec![],
            kind: Kind::Files,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_unique_and_paths_present() {
        let r = builtin();
        let mut ids: Vec<_> = r.iter().map(|r| r.id.as_str()).collect();
        ids.sort();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n, "duplicate rule ids");
        for rule in &r {
            if rule.kind != Kind::RecycleBin {
                assert!(!rule.paths.is_empty(), "{} has no paths", rule.id);
            }
            for p in &rule.paths {
                // Rules must be rooted in a known location, never a bare drive or profile.
                assert!(p.starts_with('%'), "{}: {p}", rule.id);
                assert!(p == "%TEMP%" || p.matches('\\').count() >= 1, "{}: {p} is too broad", rule.id);
            }
        }
    }
}
