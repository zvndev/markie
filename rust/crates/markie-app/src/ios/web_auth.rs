//! Cloud and Google sign-in on iPad: `ASWebAuthenticationSession`, the
//! system's in-app browser sheet that shares Safari's cookies.
//!
//! Markie Cloud hands back on `markie-rs://auth`. The session catches that
//! link and gives it to the app's `on_open_urls` callback, the same road a
//! `markie-rs://` link from another app takes (Info.plist's
//! `CFBundleURLTypes`). Google's desktop flow redirects to Markie's loopback
//! listener instead; the app stays in front while the sheet is up, so the
//! listener gets it, and the Google code closes the sheet when it is done.
use block2::RcBlock;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject};
use objc2::{define_class, msg_send, AllocAnyThread};
use objc2_foundation::{NSError, NSObjectProtocol, NSString, NSURL};
use std::cell::RefCell;

#[link(name = "AuthenticationServices", kind = "framework")]
unsafe extern "C" {}

/// The scheme Markie Cloud hands back on.
pub const CALLBACK_SCHEME: &str = "markie-rs";

define_class!(
    // The sheet asks this object which window to present over.
    #[unsafe(super(NSObject))]
    #[name = "MarkieWebAuthAnchor"]
    #[ivars = ()]
    struct Anchor;

    unsafe impl NSObjectProtocol for Anchor {}

    impl Anchor {
        #[unsafe(method(presentationAnchorForWebAuthenticationSession:))]
        fn presentation_anchor(&self, _session: &AnyObject) -> *mut AnyObject {
            // The scene keeps the window alive; the sheet only reads it.
            gpui_ios::ios::key_window().map_or(std::ptr::null_mut(), |w| Retained::as_ptr(&w) as *mut AnyObject)
        }
    }
);

impl Anchor {
    fn new() -> Retained<Self> {
        let this: Allocated<Self> = Self::alloc();
        let this = this.set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

struct Live {
    session: Retained<AnyObject>,
    _anchor: Retained<Anchor>,
}

thread_local! {
    // UIKit keeps no strong reference to a running session.
    static LIVE: RefCell<Option<Live>> = const { RefCell::new(None) };
}

/// Opens `url` in the sign-in sheet. A link back on `markie-rs://` goes to the
/// app's `on_open_urls` callback. Any sheet still up is closed first.
pub fn start(url: &str) -> Result<(), String> {
    cancel();
    let class = AnyClass::get(c"ASWebAuthenticationSession").ok_or("Sign-in is not available.")?;
    let native = NSURL::URLWithString(&NSString::from_str(url)).ok_or("The sign-in address is not valid.")?;
    let completion = RcBlock::new(move |callback: *mut NSURL, error: *mut NSError| {
        let link = unsafe { callback.as_ref() }.and_then(|u| u.absoluteString()).map(|s| s.to_string());
        let cancelled = unsafe { error.as_ref() }.is_some();
        // The handler runs on the main queue; let go of the session after.
        LIVE.with_borrow_mut(|live| live.take());
        if let Some(link) = link {
            gpui_ios::ios::deliver_open_urls(vec![link]);
        } else if cancelled {
            eprintln!("markie-rs: web sign-in closed without a link");
        }
    });
    let anchor = Anchor::new();
    unsafe {
        let session: Allocated<AnyObject> = msg_send![class, alloc];
        let session: Option<Retained<AnyObject>> = msg_send![
            session,
            initWithURL: &*native,
            callbackURLScheme: &*NSString::from_str(CALLBACK_SCHEME),
            completionHandler: &*completion
        ];
        let session = session.ok_or("Sign-in could not start.")?;
        let _: () = msg_send![&*session, setPresentationContextProvider: &*anchor];
        // Share Safari's cookies, so a person signed in to Google or Apple
        // there is not asked again.
        let _: () = msg_send![&*session, setPrefersEphemeralWebBrowserSession: false];
        let started: Bool = msg_send![&*session, start];
        if !started.as_bool() {
            return Err("Sign-in could not start.".into());
        }
        LIVE.with_borrow_mut(|live| *live = Some(Live { session, _anchor: anchor }));
    }
    Ok(())
}

/// Closes the sheet if one is up, for a flow that finished another way.
pub fn cancel() {
    if let Some(live) = LIVE.with_borrow_mut(|live| live.take()) {
        unsafe {
            let _: () = msg_send![&*live.session, cancel];
        }
    }
}

/// Whether a sign-in sheet is up.
pub fn is_open() -> bool {
    LIVE.with_borrow(|live| live.is_some())
}
