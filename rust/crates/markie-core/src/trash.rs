//! Move a file to the system Trash, on every platform Markie RS builds for.
//!
//! The `trash` crate covers the Mac, Windows and Linux. It has no iOS
//! backend, so on iOS the file goes to the Files app's Recently Deleted
//! through `-[NSFileManager trashItemAtURL:resultingItemURL:error:]`.

use std::path::Path;

/// Move `path` to the Trash. The error is a sentence for a notification.
#[cfg(not(target_os = "ios"))]
pub fn delete(path: impl AsRef<Path>) -> Result<(), String> {
    trash::delete(path.as_ref()).map_err(|e| e.to_string())
}

#[cfg(target_os = "ios")]
pub fn delete(path: impl AsRef<Path>) -> Result<(), String> {
    let path = path.as_ref();
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let Some(text) = path.to_str() else {
        return Err("The file's path is not valid text.".into());
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(text));
    let manager = NSFileManager::defaultManager();
    manager
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| e.localizedDescription().to_string())
}
