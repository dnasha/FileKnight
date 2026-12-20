use fk_knight::{clean, scan_rule, Context, CustomLocation, Mode, Status};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

fn age(p: &Path, days: u64) {
    let t = SystemTime::now() - Duration::from_secs(days * 86_400);
    let f = fs::File::options().write(true).open(p).unwrap();
    f.set_modified(t).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTimesExt;
        f.set_times(fs::FileTimes::new().set_created(t).set_modified(t)).unwrap();
    }
}

fn setup() -> (tempfile::TempDir, std::path::PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("junk");
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::write(root.join("old.log"), vec![1u8; 1000]).unwrap();
    fs::write(root.join("a/b/old.tmp"), vec![1u8; 2000]).unwrap();
    fs::write(root.join("new.log"), vec![1u8; 500]).unwrap();
    age(&root.join("old.log"), 10);
    age(&root.join("a/b/old.tmp"), 10);
    (d, root)
}

#[test]
fn scan_respects_age_patterns_and_recursion() {
    let (_d, root) = setup();
    let ctx = Context::default();
    let mut loc = CustomLocation::new("Junk", root.clone());
    loc.min_age_days = 3;
    let f = scan_rule(&loc.to_rule(), &ctx);
    assert_eq!(f.files, 2);
    assert_eq!(f.bytes, 3000);
    assert_eq!(f.kept_recent, 1);
    assert_eq!(f.status, Status::Ready);
    assert_eq!(f.blocks[0].label, "junk\\a"); // biggest block first

    loc.patterns = vec!["*.LOG".into()];
    assert_eq!(scan_rule(&loc.to_rule(), &ctx).files, 1);

    loc.patterns.clear();
    loc.recursive = false;
    assert_eq!(scan_rule(&loc.to_rule(), &ctx).files, 1);
}

#[test]
fn permanent_clean_removes_old_files_and_empty_dirs() {
    let (_d, root) = setup();
    let ctx = Context::default();
    let mut loc = CustomLocation::new("Junk", root.clone());
    loc.min_age_days = 3;
    let f = scan_rule(&loc.to_rule(), &ctx);
    let r = clean(&[&f], Mode::Permanent, &ctx, &|_, _, _| {});
    assert_eq!(r.files, 2);
    assert_eq!(r.bytes, 3000);
    assert!(!root.join("old.log").exists());
    assert!(!root.join("a").exists(), "empty folders are tidied");
    assert!(root.join("new.log").exists(), "recent files are kept");
    assert!(root.exists(), "the root itself stays");
}

#[test]
fn files_changed_after_scan_are_left_alone() {
    let (_d, root) = setup();
    let ctx = Context::default();
    let mut loc = CustomLocation::new("Junk", root.clone());
    loc.min_age_days = 3;
    let f = scan_rule(&loc.to_rule(), &ctx);
    fs::write(root.join("old.log"), b"fresh content").unwrap(); // touched after the scan
    let r = clean(&[&f], Mode::Permanent, &ctx, &|_, _, _| {});
    assert_eq!(r.files, 1);
    assert_eq!(r.changed, 1);
    assert!(root.join("old.log").exists());
}

#[test]
fn changed_file_survives_even_without_age_filter() {
    let (_d, root) = setup();
    let ctx = Context::default();
    let mut loc = CustomLocation::new("Junk", root.clone());
    loc.min_age_days = 0;
    let finding = scan_rule(&loc.to_rule(), &ctx);
    let path = root.join("old.log");
    assert!(finding.candidates.iter().any(|c| c.path == path));
    fs::write(&path, b"new content").unwrap();
    let report = clean(&[&finding], Mode::Permanent, &ctx, &|_, _, _| {});
    assert_eq!(report.changed, 1);
    assert_eq!(fs::read(path).unwrap(), b"new content");
}

#[test]
fn protected_paths_are_skipped() {
    let (_d, root) = setup();
    let ctx = Context { protected: vec![root.join("a")], ..Default::default() };
    let f = scan_rule(&CustomLocation::new("Junk", root.clone()).to_rule(), &ctx);
    assert!(f.candidates.iter().all(|c| !c.path.starts_with(root.join("a"))));
    clean(&[&f], Mode::Permanent, &ctx, &|_, _, _| {});
    assert!(root.join("a/b/old.tmp").exists());
}

#[test]
fn running_app_blocks_cleaning() {
    let (_d, root) = setup();
    let mut rule = CustomLocation::new("Junk", root.clone()).to_rule();
    rule.close_apps = vec!["Chrome.exe".into()];
    let ctx = Context { running: ["chrome.exe".to_string()].into(), ..Default::default() };
    let f = scan_rule(&rule, &ctx);
    assert_eq!(f.status, Status::Blocked(vec!["Chrome.exe".into()]));
    let r = clean(&[&f], Mode::Permanent, &ctx, &|_, _, _| {});
    assert_eq!(r.files, 0);
    assert_eq!(r.skipped_rules.len(), 1);
    assert!(root.join("old.log").exists());
}

#[test]
fn in_use_file_is_skipped() {
    let (_d, root) = setup();
    let ctx = Context::default();
    let f = scan_rule(&CustomLocation::new("Junk", root.clone()).to_rule(), &ctx);
    #[cfg(windows)]
    let _hold = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new().read(true).share_mode(1).open(root.join("old.log")).unwrap()
    };
    let r = clean(&[&f], Mode::Permanent, &ctx, &|_, _, _| {});
    if cfg!(windows) {
        assert_eq!(r.in_use, 1);
        assert!(root.join("old.log").exists());
    }
    assert_eq!(r.files, if cfg!(windows) { 2 } else { 3 });
}

#[test]
fn recycle_mode_moves_files() {
    let (_d, root) = setup();
    let ctx = Context::default();
    let mut loc = CustomLocation::new("Junk", root.clone());
    loc.patterns = vec!["new.log".into()];
    let f = scan_rule(&loc.to_rule(), &ctx);
    let r = clean(&[&f], Mode::RecycleBin, &ctx, &|_, _, _| {});
    assert_eq!(r.files, 1, "{r:?}");
    assert!(!root.join("new.log").exists());
    assert_eq!(r.freed_now(), 0, "recycled files still use space");
}

#[test]
fn builtin_scan_runs() {
    // Smoke test against the real machine: must not panic, must not clean.
    let ctx = Context::current(vec![]);
    let rules = fk_knight::rules::builtin();
    let found = fk_knight::scan_all(&rules, &ctx, &|_, _, _| {});
    assert_eq!(found.len(), rules.len());
    for f in &found {
        for root in &f.roots {
            assert!(!fk_knight::safety::is_forbidden_root(root), "{root:?}");
        }
    }
}
