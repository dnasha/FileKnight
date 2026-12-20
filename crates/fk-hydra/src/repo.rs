//! One vault ("head") for one target: a content-addressed object store plus
//! snapshot manifests.
//!
//! ```text
//! <vault root>/<repo name>/
//!   hydra.json                 repo identity (target id, name, source)
//!   objects/ab/abcdef...       file contents, named by BLAKE3 hash
//!   snapshots/<id>.json        one manifest per version
//!   tmp/                       in-flight writes, renamed into place when verified
//! ```
//!
//! Identical content is stored once, so keeping many versions of a folder
//! where little changes costs almost nothing. Every head is self-contained:
//! any single one can restore every version on its own.

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use fk_core::fsutil::atomic_write;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const FORMAT: u32 = 1;

/// A BLAKE3 hash in lowercase hex.
pub type Hash = String;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    File,
    Dir,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Path relative to the source folder with `/` separators. For a single
    /// file target this is just the file name.
    pub path: String,
    pub size: u64,
    /// Modification time, nanoseconds since the Unix epoch.
    pub mtime_ns: i128,
    pub hash: Hash,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub format: u32,
    pub id: String,
    pub created: DateTime<Utc>,
    pub source: PathBuf,
    pub kind: SourceKind,
    pub entries: Vec<Entry>,
    /// Empty directories, so a restore recreates the exact tree.
    #[serde(default)]
    pub empty_dirs: Vec<String>,
    /// Why this version exists when it wasn't a routine backup.
    #[serde(default)]
    pub note: Option<String>,
    /// Pinned versions are never pruned.
    #[serde(default)]
    pub pinned: bool,
    /// BLAKE3 over the canonical content (entries + dirs), to detect a
    /// damaged manifest.
    pub checksum: Hash,
}

impl Snapshot {
    pub fn new(source: PathBuf, kind: SourceKind, mut entries: Vec<Entry>, mut empty_dirs: Vec<String>) -> Snapshot {
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        empty_dirs.sort();
        let created = Utc::now();
        let id = format!(
            "{}-{}",
            created.format("%Y%m%d-%H%M%S%.3f").to_string().replace('.', ""),
            &uuid::Uuid::new_v4().simple().to_string()[..4]
        );
        let mut s = Snapshot {
            format: FORMAT,
            id,
            created,
            source,
            kind,
            entries,
            empty_dirs,
            note: None,
            pinned: false,
            checksum: String::new(),
        };
        s.checksum = s.compute_checksum();
        s
    }

    pub fn compute_checksum(&self) -> Hash {
        let mut h = blake3::Hasher::new();
        for e in &self.entries {
            h.update(e.path.as_bytes());
            h.update(&[0]);
            h.update(&e.size.to_le_bytes());
            h.update(&e.mtime_ns.to_le_bytes());
            h.update(e.hash.as_bytes());
            h.update(&[1]);
        }
        for d in &self.empty_dirs {
            h.update(d.as_bytes());
            h.update(&[2]);
        }
        h.finalize().to_hex().to_string()
    }

    pub fn is_intact(&self) -> bool {
        self.checksum == self.compute_checksum()
    }

    pub fn total_size(&self) -> u64 {
        self.entries.iter().map(|e| e.size).sum()
    }

    /// Same files with the same content (ignores ids, times, notes).
    pub fn same_content(&self, other: &Snapshot) -> bool {
        self.empty_dirs == other.empty_dirs
            && self.entries.len() == other.entries.len()
            && self.entries.iter().zip(&other.entries).all(|(a, b)| a.path == b.path && a.hash == b.hash)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoInfo {
    pub format: u32,
    pub target_id: String,
    pub name: String,
    pub source: PathBuf,
}

/// Outcome of loading every snapshot in a repo.
#[derive(Debug, Default)]
pub struct SnapshotScan {
    /// Intact snapshots, oldest first.
    pub good: Vec<Snapshot>,
    /// Ids of manifests that failed to parse or failed their checksum.
    pub bad: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Repo {
    pub dir: PathBuf,
}

impl Repo {
    pub fn at(dir: PathBuf) -> Repo {
        Repo { dir }
    }

    pub fn exists(&self) -> bool {
        self.dir.join("hydra.json").is_file()
    }

    /// Create the layout if missing and stamp it with the target identity.
    pub fn init(&self, info: &RepoInfo) -> Result<()> {
        for sub in ["objects", "snapshots", "tmp"] {
            fs::create_dir_all(self.dir.join(sub))
                .with_context(|| format!("create {}", self.dir.join(sub).display()))?;
        }
        let p = self.dir.join("hydra.json");
        if let Ok(existing) = fs::read(&p)
            && let Ok(i) = serde_json::from_slice::<RepoInfo>(&existing) {
                if i.target_id != info.target_id {
                    bail!(
                        "{} belongs to a different target ('{}')",
                        self.dir.display(),
                        i.name
                    );
                }
                if i.name == info.name && i.source == info.source {
                    return Ok(());
                }
            }
        atomic_write(&p, &serde_json::to_vec_pretty(info)?)
    }

    pub fn object_path(&self, hash: &str) -> PathBuf {
        self.dir.join("objects").join(&hash[..2]).join(hash)
    }

    pub fn has_object(&self, hash: &str, size: u64) -> bool {
        fs::metadata(self.object_path(hash)).map(|m| m.len() == size).unwrap_or(false)
    }

    fn tmp_path(&self) -> PathBuf {
        self.dir.join("tmp").join(format!("{}.part", uuid::Uuid::new_v4().simple()))
    }

    /// Copy `src` into the store. Returns the content hash actually written
    /// (which differs from what the caller expected if the file changed).
    pub fn put_from_file(&self, src: &Path) -> Result<(Hash, u64)> {
        let tmp = self.tmp_path();
        fs::create_dir_all(tmp.parent().unwrap())?;
        let res = copy_hashing(src, &tmp);
        let (hash, size) = match res {
            Ok(v) => v,
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        };
        self.commit_tmp(&tmp, &hash, size)?;
        Ok((hash, size))
    }

    /// Copy an object from another head, verifying it on the way.
    pub fn put_from_repo(&self, other: &Repo, hash: &str) -> Result<()> {
        let tmp = self.tmp_path();
        fs::create_dir_all(tmp.parent().unwrap())?;
        let (got, size) = match copy_hashing(&other.object_path(hash), &tmp) {
            Ok(v) => v,
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        };
        if got != hash {
            let _ = fs::remove_file(&tmp);
            bail!("source copy of {} is itself damaged", &hash[..12]);
        }
        self.commit_tmp(&tmp, hash, size)
    }

    fn commit_tmp(&self, tmp: &Path, hash: &str, size: u64) -> Result<()> {
        let dst = self.object_path(hash);
        if self.has_object(hash, size) && hash_file(&dst).map(|h| h == hash).unwrap_or(false) {
            fs::remove_file(tmp)?;
            return Ok(());
        }
        fs::create_dir_all(dst.parent().unwrap())?;
        // Stored objects are read-only; clear that before replacing a bad one.
        if let Ok(md) = fs::metadata(&dst) {
            let mut p = md.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            p.set_readonly(false);
            let _ = fs::set_permissions(&dst, p);
        }
        fs::rename(tmp, &dst).with_context(|| format!("store object {}", dst.display()))?;
        if let Ok(md) = fs::metadata(&dst) {
            let mut p = md.permissions();
            p.set_readonly(true);
            let _ = fs::set_permissions(&dst, p);
        }
        Ok(())
    }

    /// Verify an object's content. `Ok(false)` = present but damaged.
    pub fn check_object(&self, hash: &str, size: u64, deep: bool) -> ObjectState {
        let p = self.object_path(hash);
        match fs::metadata(&p) {
            Err(_) => ObjectState::Missing,
            Ok(m) if m.len() != size => ObjectState::Corrupt,
            Ok(_) if !deep => ObjectState::Ok,
            Ok(_) => match hash_file(&p) {
                Ok(h) if h == hash => ObjectState::Ok,
                Ok(_) => ObjectState::Corrupt,
                Err(_) => ObjectState::Corrupt,
            },
        }
    }

    pub fn snapshot_path(&self, id: &str) -> PathBuf {
        self.dir.join("snapshots").join(format!("{id}.json"))
    }

    pub fn write_snapshot(&self, s: &Snapshot) -> Result<()> {
        atomic_write(&self.snapshot_path(&s.id), &serde_json::to_vec_pretty(s)?)
    }

    pub fn delete_snapshot(&self, id: &str) -> Result<()> {
        match fs::remove_file(self.snapshot_path(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn load_snapshot(&self, id: &str) -> Result<Snapshot> {
        let bytes = fs::read(self.snapshot_path(id))?;
        let s: Snapshot = serde_json::from_slice(&bytes)?;
        if !s.is_intact() {
            bail!("snapshot {id} failed its checksum");
        }
        Ok(s)
    }

    pub fn snapshot_ids(&self) -> Result<Vec<String>> {
        let mut ids: Vec<String> = fs::read_dir(self.dir.join("snapshots"))?
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.strip_suffix(".json").filter(|_| !n.starts_with('.')).map(str::to_string)
            })
            .collect();
        ids.sort();
        Ok(ids)
    }

    pub fn scan_snapshots(&self) -> Result<SnapshotScan> {
        let mut out = SnapshotScan::default();
        for id in self.snapshot_ids()? {
            match self.load_snapshot(&id) {
                Ok(s) => out.good.push(s),
                Err(_) => out.bad.push(id),
            }
        }
        Ok(out)
    }

    /// All object hashes on disk.
    pub fn object_hashes(&self) -> Vec<Hash> {
        let mut out = Vec::new();
        let Ok(rd) = fs::read_dir(self.dir.join("objects")) else { return out };
        for shard in rd.flatten() {
            if let Ok(files) = fs::read_dir(shard.path()) {
                out.extend(files.flatten().map(|f| f.file_name().to_string_lossy().to_string()));
            }
        }
        out
    }

    /// Delete objects no intact snapshot references and clear stale temp
    /// files. Refuses to run while any manifest is damaged, because we can't
    /// know what a damaged manifest still needs. Returns bytes freed.
    pub fn collect_garbage(&self) -> Result<u64> {
        let scan = self.scan_snapshots()?;
        if !scan.bad.is_empty() {
            return Ok(0);
        }
        let live: std::collections::HashSet<&str> =
            scan.good.iter().flat_map(|s| s.entries.iter().map(|e| e.hash.as_str())).collect();
        let mut freed = 0;
        for h in self.object_hashes() {
            if h.len() < 2 || live.contains(h.as_str()) {
                continue;
            }
            let p = self.object_path(&h);
            let len = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            if let Ok(md) = fs::metadata(&p) {
                let mut perm = md.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                perm.set_readonly(false);
                let _ = fs::set_permissions(&p, perm);
            }
            if fs::remove_file(&p).is_ok() {
                freed += len;
            }
        }
        if let Ok(rd) = fs::read_dir(self.dir.join("tmp")) {
            for e in rd.flatten() {
                let _ = fs::remove_file(e.path());
            }
        }
        Ok(freed)
    }

    /// Bytes used on disk by this head.
    pub fn stored_bytes(&self) -> u64 {
        fk_core::fsutil::tree_size(&self.dir)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectState {
    Ok,
    Missing,
    Corrupt,
}

const BUF: usize = 1 << 20;

/// Hash a file. Large files are memory-mapped and hashed on all cores.
pub fn hash_file(p: &Path) -> Result<Hash> {
    let len = fs::metadata(p)?.len();
    let mut h = blake3::Hasher::new();
    if len >= 16 * 1024 * 1024 {
        h.update_mmap_rayon(p)?;
    } else {
        let mut f = fs::File::open(p)?;
        let mut buf = vec![0u8; BUF.min(len as usize + 1).max(8192)];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
    }
    Ok(h.finalize().to_hex().to_string())
}

/// Copy `src` to `dst` while hashing what was read, in one pass, then flush
/// `dst` to disk.
pub fn copy_hashing(src: &Path, dst: &Path) -> Result<(Hash, u64)> {
    let mut input = fs::File::open(src).with_context(|| format!("read {}", src.display()))?;
    let mut out = fs::File::create(dst).with_context(|| format!("write {}", dst.display()))?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; BUF];
    let mut total = 0u64;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        total += n as u64;
    }
    out.sync_all()?;
    Ok((h.finalize().to_hex().to_string(), total))
}
