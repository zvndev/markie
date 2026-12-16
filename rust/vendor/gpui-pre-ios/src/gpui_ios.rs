//! Native iOS platform support for GPUI.
//!
//! This crate connects GPUI to UIKit, CoreText, and Metal through the shared
//! Apple renderer. It owns iOS application lifecycle, windowing, native
//! text input, safe-area and keyboard insets, and raw touch delivery.

// Markie patch: helpers for the Files picker, drops and clipboard.
mod files_support;
// Markie patch: iOS selection rules (edit menu order, autoscroll), platform-free so its tests run on the host.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod selection_support;
// Markie patch (lane H): the pinch's scale steps, platform-free so its tests run on the host.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod pinch_support;
// Markie patch (lane L): the rules for scene sessions, platform-free so their tests run on the host.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod scene_support;
// Markie patch (lane K): the keyboard's room in a window, platform-free so its tests run on the host.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod keyboard_support;

#[cfg(target_os = "ios")]
pub mod ios;

// Markie patch: hardware keys and menu shortcuts, platform-free so its tests run on the host.
pub mod keys;

#[cfg(target_os = "ios")]
pub use ios::{IosPlatform, current_platform};

/// The foreground color used by the iOS status bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusBarContentStyle {
    /// Light status-bar content for dark backgrounds.
    Light,
    /// Dark status-bar content for light backgrounds.
    #[default]
    Dark,
}
