//! Whether a hardware keyboard is connected (iPad lane K, ENG-9510).
//!
//! Notes and Pages open an existing document without raising the on-screen
//! keyboard: a tap in the text brings it up. With a hardware keyboard there is
//! nothing to raise, so Markie gives the document the keyboard on open, as on
//! the Mac, and typing works at once. GameController's `GCKeyboard.coalesced`
//! is the keyboard every connected one feeds, or nil when none is connected.
//!
//! `MARKIE_RS_IOS_HARDWARE_KEYBOARD` (`1` or `0`) stands in for it in a debug
//! build, so a UI test can take either path: the simulator's keyboard state
//! is a Simulator.app preference shared by every simulator.
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::msg_send;

#[link(name = "GameController", kind = "framework")]
unsafe extern "C" {}

pub fn hardware_keyboard_connected() -> bool {
    if cfg!(debug_assertions)
        && let Some(value) = std::env::var_os("MARKIE_RS_IOS_HARDWARE_KEYBOARD")
    {
        return value == "1";
    }
    let Some(class) = AnyClass::get(c"GCKeyboard") else { return false };
    let keyboard: Option<Retained<AnyObject>> = unsafe { msg_send![class, coalescedKeyboard] };
    keyboard.is_some()
}
