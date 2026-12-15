//! The "Markie" folder in iCloud Drive, on iOS.
//!
//! The app's iCloud container (`NSUbiquitousContainers` in
//! `rust/ios/Info.plist`, the iCloud Documents entitlement) shows in iCloud
//! Drive as a folder named Markie: its `Documents` folder. [`find`] asks
//! Foundation for it. That call can take seconds the first time and must run
//! off the main thread. With no iCloud account, iCloud Drive turned off, or no
//! entitlement (the simulator, an ad-hoc build), there is no container and
//! Markie keeps to local storage without saying anything.
//!
//! Files there are read and saved inside `NSFileCoordinator`
//! ([`super::reading`], [`super::writing`]), so iCloud never uploads half a
//! save and a download in progress finishes before Markie reads.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();

/// The Markie folder in iCloud Drive, once [`find`] has looked. `None` before
/// that, and when iCloud is unavailable.
pub fn root() -> Option<&'static Path> {
    ROOT.get().and_then(|r| r.as_deref())
}

/// Whether `path` is in the Markie folder in iCloud Drive.
pub fn contains(path: &Path) -> bool {
    root().is_some_and(|root| path.starts_with(root))
}

/// Looks for the iCloud container, once per run, and makes its Documents
/// folder. Blocks: call it from a background thread.
pub fn find() -> Option<PathBuf> {
    ROOT.get_or_init(look).clone()
}

#[cfg(not(target_os = "ios"))]
fn look() -> Option<PathBuf> {
    None
}

#[cfg(target_os = "ios")]
fn look() -> Option<PathBuf> {
    use objc2_foundation::NSFileManager;
    let manager = NSFileManager::defaultManager();
    // No signed-in account, or iCloud Drive off: answer at once instead of
    // asking for a container that cannot exist.
    if manager.ubiquityIdentityToken().is_none() {
        eprintln!("markie-rs: iCloud Drive is unavailable; documents stay on this iPad");
        return None;
    }
    // `nil` is the first container in the entitlement.
    let Some(container) = manager.URLForUbiquityContainerIdentifier(None) else {
        eprintln!("markie-rs: no iCloud container; documents stay on this iPad");
        return None;
    };
    let docs = PathBuf::from(container.path()?.to_string()).join("Documents");
    let made = coordinate::write(&docs, || std::fs::create_dir_all(&docs));
    if let Err(e) = made {
        eprintln!("markie-rs: the Markie folder in iCloud Drive could not be made: {e}");
        return None;
    }
    Some(docs)
}

#[cfg(target_os = "ios")]
pub(super) mod coordinate {
    use std::cell::RefCell;
    use std::path::Path;
    use std::ptr::NonNull;

    use block2::StackBlock;
    use objc2_foundation::{NSFileCoordinator, NSFileCoordinatorReadingOptions, NSFileCoordinatorWritingOptions, NSString, NSURL};

    fn run<T>(path: &Path, write: bool, f: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
        let Some(text) = path.to_str() else { return f() };
        let url = NSURL::fileURLWithPath(&NSString::from_str(text));
        let coordinator = NSFileCoordinator::new();
        let job = RefCell::new(Some(f));
        let out: RefCell<Option<std::io::Result<T>>> = RefCell::new(None);
        let accessor = StackBlock::new(|_: NonNull<NSURL>| {
            if let Some(job) = job.borrow_mut().take() {
                *out.borrow_mut() = Some(job());
            }
        });
        let mut error = None;
        if write {
            coordinator.coordinateWritingItemAtURL_options_error_byAccessor(
                &url,
                NSFileCoordinatorWritingOptions::ForReplacing,
                Some(&mut error),
                &accessor,
            );
        } else {
            coordinator.coordinateReadingItemAtURL_options_error_byAccessor(
                &url,
                NSFileCoordinatorReadingOptions(0),
                Some(&mut error),
                &accessor,
            );
        }
        match out.into_inner() {
            Some(result) => result,
            None => Err(std::io::Error::other(
                error.map_or_else(|| "iCloud Drive did not allow the file to be used.".to_string(), |e| e.localizedDescription().to_string()),
            )),
        }
    }

    pub fn read<T>(path: &Path, f: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
        run(path, false, f)
    }

    pub fn write<T>(path: &Path, f: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
        run(path, true, f)
    }
}
