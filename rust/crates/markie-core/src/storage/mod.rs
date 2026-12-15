//! Where Markie's files live on iOS, and how they are reached.
//!
//! - [`container`]: paths inside the app container survive iOS moving it.
//! - [`bookmarks`]: files from outside the app reopen through
//!   security-scoped bookmarks.
//! - [`icloud`]: the Markie folder in iCloud Drive, with file coordination.
//!
//! [`reading`] and [`writing`] wrap every document read and save
//! (`document::open`, `save::atomic_write`). On the Mac, Windows and Linux
//! they only call the closure, so nothing changes there.

pub mod bookmarks;
pub mod container;
pub mod icloud;
pub mod outside;

use std::path::Path;

/// Whether Markie reaches `path` without security-scoped access: inside its
/// container, or in its own iCloud Drive folder.
pub fn is_ours(path: &Path) -> bool {
    container::is_inside(path) || icloud::contains(path)
}

/// How a save must reach the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Markie owns the folder: a temp file beside the original, renamed over it.
    Replace,
    /// Access covers the file only (a file from the Files app). The new
    /// bytes are staged in a folder Markie owns and swapped in whole
    /// ([`outside`]).
    Outside,
}

/// Runs a read of `path`. On iOS: access to an outside file is started again
/// from its bookmark if it was lost, and a file in iCloud Drive is read
/// inside a coordinated read.
pub fn reading<T>(path: &Path, f: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
    #[cfg(target_os = "ios")]
    {
        if icloud::contains(path) {
            return icloud::coordinate::read(path, f);
        }
        if !container::is_inside(path) {
            bookmarks::ensure(path);
        }
    }
    let _ = path;
    f()
}

/// Runs a save of `path`, telling the closure how to reach the file. On iOS,
/// as [`reading`], inside a coordinated write for replacing, both for iCloud
/// Drive and for a file from outside the app. An outside file's bookmark is
/// made again after the save, because the swap gave it a new identity.
pub fn writing<T>(path: &Path, f: impl FnOnce(Reach) -> std::io::Result<T>) -> std::io::Result<T> {
    #[cfg(target_os = "ios")]
    {
        if icloud::contains(path) {
            return icloud::coordinate::write(path, || f(Reach::Replace));
        }
        if !container::is_inside(path) {
            bookmarks::ensure(path);
            let saved = icloud::coordinate::write(path, || f(Reach::Outside))?;
            bookmarks::refresh(path);
            return Ok(saved);
        }
    }
    let _ = path;
    f(Reach::Replace)
}
