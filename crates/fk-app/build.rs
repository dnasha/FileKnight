//! Embeds the app icon (and version info) into fileknight.exe using the
//! Windows SDK resource compiler. Skipped with a warning when rc.exe can't be
//! found, so the build still works without the SDK.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/fileknight.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe not found; fileknight.exe will have no icon");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest.join("assets").join("fileknight.ico");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let nums: Vec<&str> = version.split(['.', '-']).take(3).collect();
    let v4 = format!("{},{},{},0", nums.first().unwrap_or(&"0"), nums.get(1).unwrap_or(&"0"), nums.get(2).unwrap_or(&"0"));
    let rc_src = format!(
        r#"1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {v4}
PRODUCTVERSION {v4}
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "FileKnight"
      VALUE "ProductName", "FileKnight"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "fileknight.exe"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = ico.display().to_string().replace('\\', "\\\\"),
    );
    let rc_path = out.join("fileknight.rc");
    let res_path = out.join("fileknight.res");
    std::fs::write(&rc_path, rc_src).unwrap();
    let status = std::process::Command::new(&rc).arg("/nologo").arg("/fo").arg(&res_path).arg(&rc_path).status();
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bin=fileknight={}", res_path.display()),
        other => println!("cargo:warning=rc.exe failed ({other:?}); fileknight.exe will have no icon"),
    }
}

/// `RC` env var, then the newest Windows 10/11 SDK.
fn find_rc() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("RC") {
        return Some(PathBuf::from(p));
    }
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits).ok()?.flatten().map(|e| e.path()).filter(|p| p.join(arch).join("rc.exe").exists()).collect();
    versions.sort();
    versions.pop().map(|v| v.join(arch).join("rc.exe"))
}
