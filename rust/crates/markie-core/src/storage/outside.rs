//! Saving a file from outside the app on iOS: a file opened from the Files
//! app, iCloud Drive or another provider's folder.
//!
//! Markie's access covers the file, not its folder, so the Mac's way (a temp
//! file beside the original, renamed over it) is not open to it. Rewriting the
//! file in place is, but a save cut short (the app killed, the iPad out of
//! power) would leave the file half written. So [`save`]:
//!
//! 1. writes the new bytes, synced, into a staging folder Markie owns on the
//!    same volume (`NSItemReplacementDirectory` for the file);
//! 2. swaps it in whole with `NSFileManager.replaceItemAtURL`, which keeps the
//!    original's attributes. A reader sees the old file or the new one.
//!
//! [`super::writing`] runs it inside an `NSFileCoordinator` write for
//! replacing, so the file's provider and other apps never read a save in the
//! middle, then makes the file's bookmark again (`bookmarks::refresh`), so
//! Recent keeps reaching the file after the swap gave it a new identity.
//!
//! If the provider refuses the swap, the bytes go in place after all, behind a
//! journal: they are first written, synced, to `Saving/` in Markie's own data
//! folder, and the journal entry is removed once the file itself is synced. A
//! save cut short is finished from the journal at the next launch ([`replay`]).
//!
//! Debug builds read two variables, for the simulator test that kills the app
//! in the middle of a save (`rust/ios/UITests/Tests/SafeSaveJTests.swift`):
//! `MARKIE_RS_IOS_SAVE_PAUSE_MS` pauses halfway through writing the bytes,
//! and `MARKIE_RS_IOS_SAVE_LEGACY=1` writes in place with no staging or
//! journal, as Markie did before, to show what the test catches.
#![cfg_attr(not(target_os = "ios"), allow(dead_code))]

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Saves `bytes` to the outside file at `path` so it is never left half
/// written. See the module docs.
pub fn save(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if test_hook("MARKIE_RS_IOS_SAVE_PAUSE_MS").is_some() {
        probe_log(&format!("save started: {} bytes", bytes.len()));
    }
    if test_hook("MARKIE_RS_IOS_SAVE_LEGACY").is_some() {
        return write_in_place(path, bytes);
    }
    match swap_in(path, bytes, &platform::staging_dir(path), platform::swap) {
        Ok(()) => Ok(()),
        Err(e) => {
            eprintln!("markie-rs: {} could not be swapped in whole ({e}); saving it in place behind a journal", path.display());
            journaled_in_place(&journal_dir(), path, bytes)
        }
    }
}

/// Stages `bytes` in `staging` and swaps the staged file in for `path`.
/// The staging folder is removed afterwards, whatever happened.
fn swap_in(
    path: &Path,
    bytes: &[u8],
    staging: &std::io::Result<PathBuf>,
    swap: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let staging = staging.as_ref().map_err(|e| std::io::Error::new(e.kind(), e.to_string()))?;
    let name = path.file_name().map_or_else(|| "document".into(), |n| n.to_string_lossy().into_owned());
    let staged = staging.join(name);
    let result = (|| {
        write_synced(&staged, bytes)?;
        swap(path, &staged)
    })();
    let _ = fs::remove_dir_all(staging);
    result
}

/// Writes and syncs a new file, pausing halfway when a debug test asks.
fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    write_with_pause(&mut file, path, bytes)?;
    file.sync_all()
}

/// The old way: truncate and rewrite the file itself.
fn write_in_place(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).open(path)?;
    write_with_pause(&mut file, path, bytes)?;
    file.sync_all()
}

fn write_with_pause(file: &mut File, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let Some(ms) = test_hook("MARKIE_RS_IOS_SAVE_PAUSE_MS").and_then(|v| v.parse::<u64>().ok()) else {
        return file.write_all(bytes);
    };
    let half = bytes.len() / 2;
    file.write_all(&bytes[..half])?;
    file.sync_all()?;
    probe_log(&format!("save paused in pid {} after {half} of {} bytes: {}", std::process::id(), bytes.len(), path.display()));
    std::thread::sleep(std::time::Duration::from_millis(ms));
    file.write_all(&bytes[half..])
}

/// A debug-only test switch. Release builds never read it.
fn test_hook(name: &str) -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The line the simulator tests wait for, in the app's `ipad-probe.log`.
fn probe_log(line: &str) {
    eprintln!("markie-rs: {line}");
    if let Ok(mut log) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::paths::data_dir().join("ipad-probe.log"))
    {
        let _ = writeln!(log, "{line}");
    }
}

fn journal_dir() -> PathBuf {
    crate::paths::data_dir().join("Saving")
}

fn journal_entry(dir: &Path, path: &Path) -> PathBuf {
    let hash = crate::clock::sha256_hex(path.to_string_lossy().as_bytes());
    dir.join(format!("{}.journal", &hash[..16]))
}

/// An entry is the target's path, a newline, then the bytes.
fn write_journal(entry: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = entry.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let temp = entry.with_extension("partial");
    let mut file = File::create(&temp)?;
    file.write_all(path.to_string_lossy().as_bytes())?;
    file.write_all(b"\n")?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&temp, entry)?;
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

fn read_journal(entry: &Path) -> Option<(PathBuf, Vec<u8>)> {
    let data = fs::read(entry).ok()?;
    let split = data.iter().position(|&b| b == b'\n')?;
    let path = PathBuf::from(String::from_utf8(data[..split].to_vec()).ok()?);
    Some((path, data[split + 1..].to_vec()))
}

/// Writes `bytes` in place, journaled first so a cut can be finished later.
fn journaled_in_place(dir: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let entry = journal_entry(dir, path);
    write_journal(&entry, path, bytes)?;
    write_in_place(path, bytes)?;
    let _ = fs::remove_file(&entry);
    Ok(())
}

/// How long after its journal entry an interrupted save's file may still
/// change and count as Markie's own cut write. A file changed later than this
/// was saved by someone else since, and the entry is dropped instead.
const REPLAY_WINDOW: std::time::Duration = std::time::Duration::from_secs(120);

/// Finishes saves that were cut short in place, once per launch, after
/// outside files have their access back. A no-op when no journal exists.
pub fn replay() {
    replay_in(&journal_dir(), |path| {
        #[cfg(target_os = "ios")]
        super::bookmarks::ensure(path);
        let _ = path;
    });
}

fn replay_in(dir: &Path, reach: impl Fn(&Path)) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten().map(|e| e.path()) {
        if entry.extension().is_some_and(|e| e == "partial") {
            // Cut while writing the journal itself: the file was never touched.
            let _ = fs::remove_file(&entry);
            continue;
        }
        let Some((path, bytes)) = read_journal(&entry) else {
            let _ = fs::remove_file(&entry);
            continue;
        };
        reach(&path);
        let written_at = fs::metadata(&entry).and_then(|m| m.modified()).ok();
        let changed_at = fs::metadata(&path).and_then(|m| m.modified()).ok();
        let ours = match (written_at, changed_at) {
            (Some(w), Some(c)) => c.duration_since(w).map_or(true, |d| d <= REPLAY_WINDOW),
            _ => false,
        };
        if ours && fs::read(&path).is_ok_and(|now| now != bytes) {
            match write_in_place(&path, &bytes) {
                Ok(()) => eprintln!("markie-rs: finished a save of {} that was cut short", path.display()),
                Err(e) => {
                    eprintln!("markie-rs: a save of {} cut short could not be finished: {e}", path.display());
                    continue;
                }
            }
        }
        let _ = fs::remove_file(&entry);
    }
}

#[cfg(target_os = "ios")]
mod platform {
    use std::path::{Path, PathBuf};

    use objc2_foundation::{NSFileManager, NSFileManagerItemReplacementOptions, NSSearchPathDirectory, NSSearchPathDomainMask, NSString, NSURL};

    fn url(path: &Path) -> std::io::Result<objc2::rc::Retained<NSURL>> {
        let text = path.to_str().ok_or_else(|| std::io::Error::other("the path is not UTF-8"))?;
        Ok(NSURL::fileURLWithPath(&NSString::from_str(text)))
    }

    /// A fresh folder of Markie's own on the file's volume, for staging.
    /// Falls back to the app's temp folder.
    pub fn staging_dir(path: &Path) -> std::io::Result<PathBuf> {
        let manager = NSFileManager::defaultManager();
        let near = url(path)?;
        if let Ok(dir) = manager.URLForDirectory_inDomain_appropriateForURL_create_error(
            NSSearchPathDirectory::ItemReplacementDirectory,
            NSSearchPathDomainMask::UserDomainMask,
            Some(&near),
            true,
        ) && let Some(p) = dir.path()
        {
            return Ok(PathBuf::from(p.to_string()));
        }
        let dir = std::env::temp_dir().join(format!("Saving-{}-{}", std::process::id(), crate::clock::now_ms()));
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// Replaces `original` with `staged` in one step, keeping the original's
    /// attributes. `staged` is moved, not copied.
    pub fn swap(original: &Path, staged: &Path) -> std::io::Result<()> {
        let manager = NSFileManager::defaultManager();
        let (original, staged) = (url(original)?, url(staged)?);
        let mut resulting = None;
        manager
            .replaceItemAtURL_withItemAtURL_backupItemName_options_resultingItemURL_error(
                &original,
                &staged,
                None,
                NSFileManagerItemReplacementOptions(0),
                Some(&mut resulting),
            )
            .map_err(|e| std::io::Error::other(e.localizedDescription().to_string()))
    }
}

/// Every other platform: only the tests reach this module, through the
/// same steps with `rename` for the swap.
#[cfg(not(target_os = "ios"))]
mod platform {
    use std::path::{Path, PathBuf};

    pub fn staging_dir(path: &Path) -> std::io::Result<PathBuf> {
        let parent = path.parent().unwrap_or(Path::new("."));
        let dir = parent.join(format!(".markie-staging-{}-{}", std::process::id(), crate::clock::now_ms()));
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    pub fn swap(original: &Path, staged: &Path) -> std::io::Result<()> {
        std::fs::rename(staged, original)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_staged_save_replaces_the_file_whole_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outside.md");
        fs::write(&path, "old text").unwrap();
        swap_in(&path, b"new text, longer than before", &platform::staging_dir(&path), platform::swap).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new text, longer than before");
        let left: Vec<_> = fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "the staging folder is gone");
    }

    #[test]
    fn a_failed_swap_keeps_the_original_and_removes_the_staging() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outside.md");
        fs::write(&path, "old text").unwrap();
        let staging = platform::staging_dir(&path);
        let staged_dir = staging.as_ref().unwrap().clone();
        let result = swap_in(&path, b"new", &staging, |_, _| Err(std::io::Error::other("refused")));
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "old text");
        assert!(!staged_dir.exists());
    }

    #[test]
    fn a_journaled_save_cut_short_is_finished_at_the_next_launch() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("Saving");
        let path = dir.path().join("outside.md");
        fs::write(&path, "old text").unwrap();
        // The app died after the journal and half the in-place write.
        write_journal(&journal_entry(&journal, &path), &path, b"the whole new text").unwrap();
        fs::write(&path, "the whole").unwrap();
        replay_in(&journal, |_| {});
        assert_eq!(fs::read_to_string(&path).unwrap(), "the whole new text");
        assert_eq!(fs::read_dir(&journal).unwrap().count(), 0);
    }

    #[test]
    fn a_finished_journaled_save_leaves_no_entry() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("Saving");
        let path = dir.path().join("outside.md");
        fs::write(&path, "old").unwrap();
        journaled_in_place(&journal, &path, b"new").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(fs::read_dir(&journal).unwrap().count(), 0);
    }

    #[test]
    fn a_journal_cut_while_being_written_is_dropped_and_the_file_kept() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("Saving");
        fs::create_dir_all(&journal).unwrap();
        let path = dir.path().join("outside.md");
        fs::write(&path, "old").unwrap();
        fs::write(journal.join("abc.partial"), "half").unwrap();
        replay_in(&journal, |_| {});
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        assert_eq!(fs::read_dir(&journal).unwrap().count(), 0);
    }

    #[test]
    fn a_file_saved_by_someone_else_since_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("Saving");
        let path = dir.path().join("outside.md");
        fs::write(&path, "old").unwrap();
        write_journal(&journal_entry(&journal, &path), &path, b"markie's cut save").unwrap();
        fs::write(&path, "another app's save").unwrap();
        let later = std::time::SystemTime::now() + REPLAY_WINDOW + std::time::Duration::from_secs(60);
        File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        replay_in(&journal, |_| {});
        assert_eq!(fs::read_to_string(&path).unwrap(), "another app's save");
        assert_eq!(fs::read_dir(&journal).unwrap().count(), 0);
    }
}
