//! GPUI focus chooses an editor inside the view. AppKit separately chooses
//! which view receives typed text. After a sheet or child view resigns,
//! the window itself can be first responder: menu actions still work but
//! ordinary letters beep. Return just that missing part of the focus chain.

#[cfg(target_os = "macos")]
pub(super) fn restore_if_unclaimed(window: &gpui_kit::Window) {
    use objc2_app_kit::{NSResponder, NSView};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else { return };
    // SAFETY: GPUI lends the live view for this window on the main thread.
    let view = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    let Some(native) = view.window() else { return };
    if native.attachedSheet().is_some() { return; }
    let fallback: &NSResponder = &native;
    if let Some(responder) = native.firstResponder()
        && !std::ptr::eq(&*responder, fallback)
    {
        // Let an active text field, web view or other native control keep focus.
        return;
    }
    if !native.makeFirstResponder(Some(view)) {
        crate::logs::trace_input(|| "AppKit declined to return input to the editor".into());
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn restore_if_unclaimed(_: &gpui_kit::Window) {}
