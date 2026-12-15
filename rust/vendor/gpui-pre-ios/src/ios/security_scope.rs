//! Markie patch: security-scoped access to files outside the app container.
//!
//! A URL from the Files picker or a drop opened in place only grants access
//! while `startAccessingSecurityScopedResource` is in effect. GPUI hands paths,
//! not URLs, to the app, so access is started here and held for the rest of
//! the app session. Bookmarks, for access after a relaunch, are the app's job.

use objc2::{Message, rc::Retained};
use objc2_foundation::NSURL;
use std::cell::RefCell;

thread_local! {
    static HELD: RefCell<Vec<Retained<NSURL>>> = const { RefCell::new(Vec::new()) };
}

/// Starts security-scoped access to `url` and keeps it for the session.
/// URLs inside the app's own container need no scope; starting it on them is
/// a harmless no-op that returns false.
pub(super) fn hold(url: &NSURL) {
    if unsafe { url.startAccessingSecurityScopedResource() } {
        HELD.with(|held| held.borrow_mut().push(url.retain()));
    }
}

/// The same, from a thread other than the main one (an item provider's
/// completion handler). `NSURL` cannot cross threads here, so the access is
/// started and the URL is deliberately kept alive for the session.
pub(super) fn hold_off_main(url: &NSURL) {
    if unsafe { url.startAccessingSecurityScopedResource() } {
        std::mem::forget(url.retain());
    }
}
