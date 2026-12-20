//! One way to write a file the user owns: a temp file beside the original,
//! fsynced, then renamed over it, keeping permission bits and (on macOS)
//! extended attributes such as Finder tags. A port of `electron/atomic-write.js`.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

fn temp_path_for(target: &Path) -> PathBuf {
    let name = target.file_name().map_or_else(|| "document".into(), |n| n.to_string_lossy().into_owned());
    let nonce = format!(
        "{:x}-{:x}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    );
    target.with_file_name(format!("{name}.markie-{nonce}.tmp"))
}

/// What the Office reader actually opened. The content check is independent
/// of mtime, which some sync providers preserve across external edits.
#[derive(Debug, PartialEq, Eq)]
pub struct SourceVersion {
    #[cfg(unix)]
    identity: (u64, u64),
    size: u64,
    hash: u64,
}

impl SourceVersion {
    fn from_bytes(_meta: &fs::Metadata, bytes: &[u8]) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            #[cfg(unix)]
            identity: (_meta.dev(), _meta.ino()),
            size: bytes.len() as u64,
            hash: crate::disk::content_hash(bytes),
        }
    }

    pub fn read(path: &Path) -> std::io::Result<(Vec<u8>, Self)> {
        crate::storage::reading(path, || Self::read_uncoordinated(path))
    }

    fn read_uncoordinated(path: &Path) -> std::io::Result<(Vec<u8>, Self)> {
        let file = File::open(path)?;
        let meta = file.metadata()?;
        let mut bytes = Vec::new();
        file.take(crate::document::MAX_DOC_BYTES).read_to_end(&mut bytes)?;
        if bytes.len() as u64 >= crate::document::MAX_DOC_BYTES {
            return Err(std::io::Error::other("The document is too large to open."));
        }
        let version = Self::from_bytes(&meta, &bytes);
        Ok((bytes, version))
    }

    fn check(&self, path: &Path) -> std::io::Result<()> {
        let changed = || std::io::Error::other("The original changed or is no longer available. Use Save As to keep your edits in a new file.");
        if fs::metadata(path).map_err(|_| changed())?.len() != self.size
            || Self::read_uncoordinated(path).map_err(|_| changed())?.1 != *self
        {
            return Err(changed());
        }
        Ok(())
    }

    pub fn replace(&self, path: &Path, bytes: &[u8]) -> std::io::Result<Self> {
        crate::storage::writing(path, |reach| {
            match reach {
                crate::storage::Reach::Replace => replace(path, bytes, Some(self))?,
                crate::storage::Reach::Outside => {
                    self.check(path)?;
                    crate::storage::outside::save(path, bytes)?;
                }
            }
            Ok(Self::from_bytes(&fs::metadata(path)?, bytes))
        })
    }
}

/// Write `bytes` to `path` so a reader only ever sees the old file or the new one.
/// Symlinks are followed, so saving through one updates the file it points at.
///
/// On iOS a file from the Files app cannot take a temp file beside it: access
/// covers the file, not its folder. It is staged in a folder Markie owns and
/// swapped in whole (`storage::outside`). Both it and a file in iCloud Drive
/// are saved inside a coordinated write (`storage::writing`).
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    crate::storage::writing(path, |reach| match reach {
        crate::storage::Reach::Replace => replace(path, bytes, None),
        crate::storage::Reach::Outside => crate::storage::outside::save(path, bytes),
    })
}

fn replace(path: &Path, bytes: &[u8], expected: Option<&SourceVersion>) -> std::io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let existing = fs::metadata(&target).ok();
    let temp = temp_path_for(&target);
    let result = (|| {
        let mut file = File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        if let Some(meta) = &existing {
            fs::set_permissions(&temp, meta.permissions())?;
            #[cfg(unix)]
            copy_xattrs(&target, &temp);
        }
        if let Some(expected) = expected {
            expected.check(&target)?;
        }
        fs::rename(&temp, &target)?;
        if let Some(dir) = target.parent() {
            // Persist the rename itself. Best effort: not every platform allows
            // opening a directory.
            if let Ok(d) = File::open(dir) {
                let _ = d.sync_all();
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(unix)]
fn copy_xattrs(from: &Path, to: &Path) {
    const MAX_XATTRS: usize = 32;
    let Ok(names) = xattr::list(from) else { return };
    for name in names.take(MAX_XATTRS) {
        if let Ok(Some(value)) = xattr::get(from, &name) {
            let _ = xattr::set(to, &name, &value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_write_does_not_replace_an_external_edit_or_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft.docx");
        fs::write(&path, b"first").unwrap();
        let (original, baseline) = SourceVersion::read(&path).unwrap();
        assert_eq!(original, b"first");
        let stamp = fs::metadata(&path).unwrap().modified().unwrap();
        fs::write(&path, b"other").unwrap();
        File::options().write(true).open(&path).unwrap().set_modified(stamp).unwrap();
        assert!(baseline.replace(&path, b"mine").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"other");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        fs::remove_file(&path).unwrap();
        assert!(baseline.replace(&path, b"mine").is_err());
        assert!(!path.exists());
    }

    #[test]
    fn checked_write_advances_only_the_successful_writers_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft.rtf");
        fs::write(&path, b"initial").unwrap();
        let (_, v1) = SourceVersion::read(&path).unwrap();
        let v2 = v1.replace(&path, b"second").unwrap();
        assert!(v1.replace(&path, b"stale").is_err());
        v2.replace(&path, b"third").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"third");
    }

    #[cfg(unix)]
    #[test]
    fn a_replacement_with_identical_bytes_is_a_different_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft.odt");
        fs::write(&path, b"first").unwrap();
        let (_, version) = SourceVersion::read(&path).unwrap();
        atomic_write(&path, b"first").unwrap();
        assert!(version.replace(&path, b"mine").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"first");
    }

    #[test]
    fn replaces_contents_and_keeps_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        fs::write(&path, "old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        atomic_write(&path, b"new").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let leftovers: Vec<_> = fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(leftovers.len(), 1, "no temp file left behind");
    }

    #[cfg(unix)]
    #[test]
    fn follows_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.md");
        let link = dir.path().join("link.md");
        fs::write(&real, "a").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        atomic_write(&link, b"b").unwrap();
        assert_eq!(fs::read_to_string(&real).unwrap(), "b");
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    }
}
