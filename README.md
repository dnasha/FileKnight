# FileKnight

Back up important files to multiple drives and review disk space you can reclaim on Windows.
File Hydra keeps versioned backups. File Knight finds temporary files and caches.

![Castle](docs/castle.png)

| Component | Status |
|---|---|
| **File Hydra**: multi-head versioned backups that heal themselves | Working |
| **File Knight**: map and clear space that is safe to reclaim | Working |

Dark and light (parchment) themes are in Settings; the About page explains every feature.

## First run

1. [Build the app](#building) and open `fileknight.exe`.
2. In **File Hydra**, try a folder of test files. Choose two vaults, preferably on separate
   physical disks. Back up the folder, run a deep check and restore into an empty folder.
3. In **File Knight**, survey the disk and review the selected categories. Leave
   **Delete permanently** off while testing. A custom cleanup rule can include
   personal files, so check its folder and filters carefully.

Selecting **Recycle Bin** as a cleanup category permanently empties the bin across
drives, even when **Delete permanently** is off. Avoid cleanup on network shares
and drives without a working Recycle Bin.

Keep vaults, configuration and logs private. They can contain copies of your files
and details about your local folders.

## File Hydra

Point the Hydra at any number of files or folders. Each target is kept in **two or
more vaults ("heads")**, ideally on different physical disks. Every head holds a
full, independent history, so any one of them can restore any version on its own.

- **Backs up on a timer or on change.** Change mode waits until the source has been
  quiet for a set time and never runs more often than a minimum interval, so apps
  that save constantly (games, databases) aren't caught mid-write. A copy is also
  rejected and retried if the file changes while being read.
- **Keeps history cheaply.** Content is stored once per head, addressed by its
  BLAKE3 hash, so unchanged files cost nothing across versions. You choose how many
  versions to keep; pinned versions are kept forever.
- **Spots stale and damaged copies.** *Check* compares the source with the latest
  version and confirms every stored file is present. *Deep check* re-hashes
  everything to catch silent bit-rot (scheduled weekly by default).
- **Heals itself.** A damaged or missing copy in one head is regrown from a healthy
  head, or from the live source if it still matches. A replaced or emptied drive is
  refilled the same way.
- **Restores safely.** Restore to any folder, or back in place: the current state is
  saved as a version first, so a restore can be undone.
- **Keeps guarding in the background.** A small process (`fileknight --agent`)
  starts at sign-in while anything is tracked and runs the schedule when the window
  is closed. Turn this off in Settings to back up only while the app is open.
  While it runs, a castle icon sits in the notification area (tray). Double-click opens
  FileKnight; right-click › Exit stops backing up until you start it again or next sign-in.



### Vault layout

```
<vault root>\<target>-<id>\
  hydra.json            which target this vault belongs to
  objects\ab\abcd...    file contents, named by BLAKE3 hash (read-only)
  snapshots\<id>.json   one manifest per version, with its own checksum
  tmp\                  in-flight writes; renamed into place only once verified
```

## File Knight

A size map in the spirit of WinDirStat, but it only shows space that is **safe to
reclaim**: things Windows or your apps rebuild or re-download on their own.

- **35 known areas**: your and Windows' temp files, error reports, crash dumps,
  thumbnail/icon caches, Delivery Optimization and Windows Update downloads, old
  servicing logs, DirectX/NVIDIA/AMD/Intel shader caches, browser caches (Chrome, Edge,
  Brave, Vivaldi, Firefox), Discord/VS Code/Steam/Teams caches, and developer caches
  (npm, Yarn, pnpm, pip, NuGet, Cargo, Go, Gradle). Previous Windows installations are
  measured and handed to Disk Cleanup, which has the rights to remove them.
- **Safe by default.** Areas that cost something (re-downloads, permanent deletion of the
  Recycle Bin) are marked *Caution* and start unselected. Temp folders keep anything from
  the last day. Browser and app caches are skipped while that app is running.
- **Your own folders.** Add any folder to keep clear, optionally only files older than N
  days or matching patterns like `*.log`. System folders, profile roots and anything
  File Hydra protects are refused.
- **Re-checks before deleting.** Every file is checked again right before removal
  against the scan size, modification time, age rule and protected paths. Avoid
  moving or replacing folders between a scan and cleanup.
- **Recycle Bin by default**, or permanent deletion if you tick the box. A lifetime
  "dragons slain" tally tracks what you've reclaimed.
- **Administrator areas** (Windows temp, system dumps, update caches) are shown with a
  *Restart as administrator* button, plus shortcuts to Disk Cleanup, Storage Sense and
  component-store cleanup.

![Knight](docs/knight.png)

## Building

Requires a recent stable Rust toolchain (edition 2024).

```powershell
cargo test --workspace --locked
cargo build --workspace --release --locked
```

This produces `target\release\fileknight.exe` (the app) and `target\release\fkcli.exe`.

## Command line

The examples assume `fkcli` is on your PATH. Substitute your own source, target name,
version ID and restore folder. The cleanup example previews the selection.

```powershell
fkcli hydra add "$env:USERPROFILE\Saved Games\MyGame" --every 30
fkcli hydra list
fkcli hydra backup mygame
fkcli hydra check mygame --deep
fkcli hydra heal mygame
fkcli hydra versions mygame
fkcli hydra restore mygame 20261217-1430 --to D:\restored
```

```powershell
fkcli knight scan --details
fkcli knight clean --selected            # dry run: shows what would go
fkcli knight add D:\Builds\logs --only "*.log" --older-than 14
```

`--data-dir <folder>` works with both programs and keeps data out of
`%APPDATA%\FileKnight` (handy for testing). Placing a file named `portable` next to
the executable does the same with `.\data`.

## Project layout

```
crates/fk-core    paths, disks (physical-disk detection), locks, atomic IO, Recycle Bin, autostart
crates/fk-hydra   File Hydra engine, guardian scheduler, file watching
crates/fk-knight  File Knight rules, scanner, cleaner, safety checks
crates/fk-app     egui desktop app + background guardian (--agent)
crates/fk-cli     command-line interface
```

## License

[MIT](LICENSE)

## Development

FileKnight was co-developed with AI assistance from Claude Opus 5.5 and GPT 6.3 Astra.
