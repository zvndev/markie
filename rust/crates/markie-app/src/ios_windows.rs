//! More than one window on iPad. File › New Window (⌥⌘N) asks iPadOS for a
//! second scene, and a window iPadOS opens on its own (the app's "New
//! Window" in the Dock or the window switcher) gets a workspace too. Each
//! window is its own workspace, as on the Mac. The Mac opens one window and
//! never builds this module.

use crate::workspace::Workspace;
use gpui_kit::component::{Theme, TitleBar};
use gpui_kit::*;

actions!(markie, [NewWindow]);

pub fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("cmd-alt-n", NewWindow, None)]);
    cx.on_action(|_: &NewWindow, cx| open_window(cx));
}

/// A window with a fresh workspace. GPUI's iOS backend asks iPadOS for the
/// scene it lives in.
pub fn open_window(cx: &mut App) {
    let options = WindowOptions { window_min_size: Some(size(px(600.), px(400.))), ..TitleBar::window_options() };
    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        Theme::sync_system_appearance(Some(window), cx);
        window.set_window_title(markie_core::paths::APP_NAME);
        let view = cx.new(|cx| Workspace::new(Vec::new(), window, cx));
        let focus = view.read(cx).startup_focus(cx);
        window.defer(cx, move |window, cx| focus.focus(window, cx));
        view
    });
    if let Err(error) = opened {
        eprintln!("markie-rs: could not open a window: {error:#}");
    }
}
