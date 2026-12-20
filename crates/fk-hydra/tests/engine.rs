use fk_hydra::engine::{self, no_progress, Health, HeadStatus, RestoreDest};
use fk_hydra::repo::Repo;
use fk_hydra::{Settings, Target};
use std::fs;
use std::path::{Path, PathBuf};

struct Fx {
    _dir: tempfile::TempDir,
    root: PathBuf,
    t: Target,
}

fn fixture(depth: u32) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let src = root.join("save");
    fs::create_dir_all(src.join("slot1")).unwrap();
    fs::create_dir_all(src.join("empty")).unwrap();
    fs::write(src.join("slot1/game.sav"), b"level 1").unwrap();
    fs::write(src.join("settings.ini"), b"volume=5").unwrap();
    fs::write(src.join("big.bin"), vec![7u8; 3 * 1024 * 1024]).unwrap();
    let mut t = Target::new("Test Save", src, vec![root.join("headA"), root.join("headB")], &Settings::default());
    t.history_depth = depth;
    Fx { _dir: dir, root, t }
}

fn repo(fx: &Fx, i: usize) -> Repo {
    Repo::at(fx.t.repo_dir(&fx.t.replicas[i]))
}

fn write_later(p: &Path, data: &[u8]) {
    // Ensure the mtime moves even on coarse clocks.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(p, data).unwrap();
}

fn damage(p: &Path) {
    let mut perm = fs::metadata(p).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    fs::set_permissions(p, perm).unwrap();
    let mut b = fs::read(p).unwrap();
    b[0] ^= 0xFF;
    fs::write(p, b).unwrap();
}

#[test]
fn backup_writes_both_heads_and_skips_unchanged() {
    let fx = fixture(10);
    let r = engine::backup(&fx.t, None, &no_progress).unwrap();
    assert!(r.snapshot_id.is_some());
    assert_eq!(r.files, 3);
    assert_eq!(r.heads_written.len(), 2);
    for i in 0..2 {
        assert_eq!(repo(&fx, i).snapshot_ids().unwrap().len(), 1);
        assert_eq!(repo(&fx, i).object_hashes().len(), 3);
    }
    let r2 = engine::backup(&fx.t, None, &no_progress).unwrap();
    assert!(r2.snapshot_id.is_none(), "unchanged source must not create a version");
    assert_eq!(r2.bytes_written, 0);
}

#[test]
fn dedup_and_pruning() {
    let fx = fixture(3);
    engine::backup(&fx.t, None, &no_progress).unwrap();
    for n in 2..=6 {
        write_later(&fx.t.source.join("slot1/game.sav"), format!("level {n}").as_bytes());
        let r = engine::backup(&fx.t, None, &no_progress).unwrap();
        assert!(r.snapshot_id.is_some());
        assert_eq!(r.changed_files, 1);
        assert!(r.bytes_written < 100, "only the changed file is stored again");
    }
    let r = repo(&fx, 0);
    assert_eq!(r.snapshot_ids().unwrap().len(), 3);
    // 3 versions of game.sav + settings + big = 5 objects; older ones were collected.
    assert_eq!(r.object_hashes().len(), 5);
    let v = engine::versions(&fx.t);
    assert_eq!(v.len(), 3);
    assert!(v.iter().all(|x| x.heads == 2));
}

#[test]
fn pinned_versions_survive_pruning() {
    let fx = fixture(2);
    let first = engine::backup(&fx.t, None, &no_progress).unwrap().snapshot_id.unwrap();
    engine::set_pinned(&fx.t, &first, true).unwrap();
    for n in 2..=5 {
        write_later(&fx.t.source.join("settings.ini"), format!("volume={n}").as_bytes());
        engine::backup(&fx.t, None, &no_progress).unwrap();
    }
    let v = engine::versions(&fx.t);
    assert_eq!(v.len(), 3);
    assert!(v.iter().any(|x| x.id == first && x.pinned));
}

#[test]
fn detects_corruption_and_heals_from_other_head() {
    let fx = fixture(10);
    engine::backup(&fx.t, None, &no_progress).unwrap();
    let rep = engine::check(&fx.t, true, &no_progress).unwrap();
    assert_eq!(rep.health, Health::Healthy, "{}", rep.summary);

    let a = repo(&fx, 0);
    let victim = a.object_hashes().into_iter().next().unwrap();
    damage(&a.object_path(&victim));

    let quick = engine::check(&fx.t, false, &no_progress).unwrap();
    assert_eq!(quick.health, Health::Healthy, "same-size damage needs a deep check");
    let deep = engine::check(&fx.t, true, &no_progress).unwrap();
    assert_eq!(deep.health, Health::Degraded);
    assert_eq!(deep.heads[0].status, HeadStatus::Wounded);
    assert_eq!(deep.heads[0].corrupt_objects, vec![victim.clone()]);
    assert_eq!(deep.heads[1].status, HeadStatus::Healthy);

    let fix = engine::repair(&fx.t, &no_progress).unwrap();
    assert_eq!(fix.restored_objects, 1);
    assert!(fix.unrecoverable.is_empty());
    assert_eq!(engine::check(&fx.t, true, &no_progress).unwrap().health, Health::Healthy);
}

#[test]
fn regrows_a_lost_head() {
    let fx = fixture(10);
    engine::backup(&fx.t, None, &no_progress).unwrap();
    write_later(&fx.t.source.join("settings.ini"), b"volume=9");
    engine::backup(&fx.t, None, &no_progress).unwrap();
    // Wipe head B entirely.
    let b = repo(&fx, 1);
    fs::remove_dir_all(fx.root.join("headB")).ok();
    if b.dir.exists() {
        // read-only objects can block remove_dir_all on Windows
        engine::delete_vaults(&Target { replicas: vec![fx.t.replicas[1].clone()], ..fx.t.clone() }, false).unwrap();
    }
    let rep = engine::check(&fx.t, false, &no_progress).unwrap();
    assert_eq!(rep.health, Health::Degraded);
    assert_eq!(rep.heads[1].missing_snapshots.len(), 2);
    let fix = engine::repair(&fx.t, &no_progress).unwrap();
    assert_eq!(fix.restored_versions, 2);
    assert_eq!(engine::check(&fx.t, true, &no_progress).unwrap().health, Health::Healthy);
}

#[test]
fn damaged_everywhere_is_critical_but_source_can_heal() {
    let fx = fixture(10);
    engine::backup(&fx.t, None, &no_progress).unwrap();
    let h = blake3::hash(b"volume=5").to_hex().to_string();
    damage(&repo(&fx, 0).object_path(&h));
    damage(&repo(&fx, 1).object_path(&h));
    let rep = engine::check(&fx.t, true, &no_progress).unwrap();
    assert_eq!(rep.health, Health::Critical);
    assert_eq!(rep.unrecoverable, vec![h.clone()]);
    // The live file still matches the latest version, so it can regrow the heads.
    let fix = engine::repair(&fx.t, &no_progress).unwrap();
    assert!(fix.unrecoverable.is_empty(), "{fix:?}");
    assert_eq!(engine::check(&fx.t, true, &no_progress).unwrap().health, Health::Healthy);
}

#[test]
fn stale_when_source_changes() {
    let fx = fixture(10);
    engine::backup(&fx.t, None, &no_progress).unwrap();
    write_later(&fx.t.source.join("slot1/game.sav"), b"level 99");
    let rep = engine::check(&fx.t, false, &no_progress).unwrap();
    assert_eq!(rep.health, Health::Stale);
    assert!(rep.source_changed);
}

#[test]
fn restore_to_folder_and_in_place() {
    let fx = fixture(10);
    let v1 = engine::backup(&fx.t, None, &no_progress).unwrap().snapshot_id.unwrap();
    write_later(&fx.t.source.join("slot1/game.sav"), b"level 50 - ruined");
    fs::write(fx.t.source.join("slot1/extra.tmp"), b"junk").unwrap();
    engine::backup(&fx.t, None, &no_progress).unwrap();

    // To a separate folder: the source is untouched.
    let out = fx.root.join("out");
    let r = engine::restore(&fx.t, &v1, &RestoreDest::Folder(out.clone()), false, &no_progress).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(fs::read(out.join("save/slot1/game.sav")).unwrap(), b"level 1");
    assert!(out.join("save/empty").is_dir());
    assert!(!out.join("save/slot1/extra.tmp").exists());
    assert_eq!(fs::read(fx.t.source.join("slot1/game.sav")).unwrap(), b"level 50 - ruined");

    // In place: current state is saved first, extras removed.
    write_later(&fx.t.source.join("settings.ini"), b"volume=0");
    let r = engine::restore(&fx.t, &v1, &RestoreDest::Original, true, &no_progress).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert!(r.safety_snapshot.is_some());
    assert_eq!(fs::read(fx.t.source.join("slot1/game.sav")).unwrap(), b"level 1");
    assert_eq!(fs::read(fx.t.source.join("settings.ini")).unwrap(), b"volume=5");
    assert!(!fx.t.source.join("slot1/extra.tmp").exists());
    assert_eq!(r.files_removed, 1);
    // Restored mtimes match, so the source is no longer "out of date".
    assert_eq!(engine::check(&fx.t, false, &no_progress).unwrap().health, Health::Healthy);
    let safety = engine::versions(&fx.t).into_iter().find(|v| v.note.as_deref() == Some("Before restore"));
    assert!(safety.is_some());
}

#[test]
fn single_file_target() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("notes.txt");
    fs::write(&f, b"v1").unwrap();
    let t = Target::new("Notes", f.clone(), vec![dir.path().join("A"), dir.path().join("B")], &Settings::default());
    let v1 = engine::backup(&t, None, &no_progress).unwrap().snapshot_id.unwrap();
    write_later(&f, b"v2");
    engine::backup(&t, None, &no_progress).unwrap();
    engine::restore(&t, &v1, &RestoreDest::Original, true, &no_progress).unwrap();
    assert_eq!(fs::read(&f).unwrap(), b"v1");
    assert!(dir.path().join("A").read_dir().unwrap().count() > 0);
}

#[test]
fn excludes_are_respected() {
    let mut fx = fixture(10);
    fs::write(fx.t.source.join("crash.log"), b"x").unwrap();
    fx.t.excludes = vec!["*.log".into(), "slot1".into()];
    let r = engine::backup(&fx.t, None, &no_progress).unwrap();
    assert_eq!(r.files, 2); // settings.ini + big.bin
}
