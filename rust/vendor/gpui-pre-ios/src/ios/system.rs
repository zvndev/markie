//! Markie patch: system services the iPad app reaches through GPUI's iOS
//! backend. Upstream gpui_ios has none of these.
//!
//! - `top_view_controller`: the controller a sheet (print, share, sign-in)
//!   is presented from.
//! - `share_paths`: the share sheet, which stands in for Reveal in Finder and
//!   Open With on iPad.
//! - `deliver_open_urls`: hands URLs to the app's `on_open_urls` callback, as
//!   if the scene had received them. The sign-in sheet's `markie-rs://`
//!   hand-back takes the same road as a link opened from another app.
use super::application::current_platform;
use gpui_apple::main_thread_marker;
use objc2::{
    msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, AnyObject},
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSString, NSURL};
use objc2_ui_kit::{UIApplication, UIViewController, UIWindow};
use std::path::PathBuf;

/// The key window of the app's scene.
pub fn key_window() -> Option<Retained<UIWindow>> {
    // Markie patch (lane A): with more than one window, the key window's scene.
    if let Some(scene) = current_platform().and_then(|p| p.application.key_window_scene()) {
        let windows = scene.windows();
        return windows.iter().find(|w| w.isKeyWindow()).or_else(|| windows.firstObject());
    }
    #[allow(deprecated)]
    UIApplication::sharedApplication(main_thread_marker()?).keyWindow()
}

/// The front-most presented view controller of the key window.
pub fn top_view_controller() -> Option<Retained<UIViewController>> {
    let mut controller = key_window()?.rootViewController()?;
    while let Some(presented) = controller.presentedViewController() {
        controller = presented;
    }
    Some(controller)
}

/// A small rect at the top centre of `controller`'s view, for the popover
/// anchor every iPad sheet needs.
pub fn anchor_rect(controller: &UIViewController) -> CGRect {
    let bounds = controller.view().map(|v| v.bounds()).unwrap_or(CGRect::new(CGPoint::new(0., 0.), CGSize::new(800., 600.)));
    CGRect::new(CGPoint::new(bounds.size.width / 2., 60.), CGSize::new(1., 1.))
}

/// Points a sheet's popover (on iPad every activity sheet is one) at the top
/// of `controller`'s view, with no arrow.
///
/// # Safety
/// `sheet` must be a UIViewController.
pub unsafe fn anchor_popover(sheet: &AnyObject, controller: &UIViewController) {
    let popover: *mut AnyObject = unsafe { msg_send![sheet, popoverPresentationController] };
    if let Some(popover) = unsafe { popover.as_ref() } {
        let view = controller.view();
        let rect = anchor_rect(controller);
        unsafe {
            let _: () = msg_send![popover, setSourceView: view.as_deref()];
            let _: () = msg_send![popover, setSourceRect: rect];
            let _: () = msg_send![popover, setPermittedArrowDirections: 0usize];
        }
    }
}

/// The share sheet for local files: Save to Files, AirDrop, Open in another
/// app. On iPad it replaces Reveal in Finder.
pub fn share_paths(paths: &[PathBuf]) {
    log::info!("GPUI iOS: share sheet for {} file(s)", paths.len());
    let Some(controller) = top_view_controller() else {
        log::error!("GPUI iOS: no view controller for the share sheet");
        return;
    };
    let Some(class) = AnyClass::get(c"UIActivityViewController") else { return };
    let urls: Vec<Retained<NSURL>> = paths.iter().map(|p| NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy()))).collect();
    if urls.is_empty() {
        return;
    }
    let items = NSArray::from_retained_slice(&urls);
    unsafe {
        let sheet: Allocated<AnyObject> = msg_send![class, alloc];
        let sheet: Option<Retained<AnyObject>> =
            msg_send![sheet, initWithActivityItems: &*items, applicationActivities: std::ptr::null::<AnyObject>()];
        let Some(sheet) = sheet else { return };
        anchor_popover(&sheet, &controller);
        let _: () = msg_send![&*controller, presentViewController: &*sheet, animated: true, completion: std::ptr::null::<AnyObject>()];
    }
}

/// Hands `urls` to the app's `on_open_urls` callback, as a scene's
/// `openURLContexts` does.
pub fn deliver_open_urls(urls: Vec<String>) {
    if urls.is_empty() {
        return;
    }
    if let Some(platform) = current_platform() {
        platform.application.open_urls.with(|callback| callback(urls));
    }
}
