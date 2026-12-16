//! Markie patch (iPad lane K, ENG-9510): how much of a window the on-screen
//! keyboard covers, and how far to scroll a caret it hides. Platform-free, so
//! the rules have host tests.
//!
//! UIKit reports the keyboard's frame in the screen's coordinates. Only a
//! keyboard docked at the foot of the screen and as wide as it takes room
//! from a window, as `keyboardLayoutGuide` does by default
//! (`followsUndockedKeyboard` off): a floating, split or undocked keyboard
//! floats over the content and leaves the layout alone. In Stage Manager only
//! the part of the keyboard over this window counts.

/// A rectangle in points: origin at the top left, y growing down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub(crate) fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }

    fn max_x(self) -> f32 {
        self.x + self.width
    }

    fn max_y(self) -> f32 {
        self.y + self.height
    }

    fn is_empty(self) -> bool {
        !(self.width > 0. && self.height > 0.)
    }
}

/// How close, in points, the keyboard's edges must come to the screen's to
/// count as docked and full width.
const EDGE_SLOP: f32 = 1.;

/// Whether a keyboard frame, in the screen's coordinates, is docked: its foot
/// on (or past) the foot of the screen and as wide as the screen. The
/// hardware keyboard's shortcut bar is docked too, unless it is minimized to
/// its small floating button.
pub(crate) fn is_docked(keyboard: Rect, screen: Rect) -> bool {
    !keyboard.is_empty()
        && keyboard.max_y() >= screen.max_y() - EDGE_SLOP
        && keyboard.x <= screen.x + EDGE_SLOP
        && keyboard.max_x() >= screen.max_x() - EDGE_SLOP
}

/// How many points at the foot of a window of `window_width` by
/// `window_height` the keyboard covers. `keyboard` is in the window's own
/// coordinates. A keyboard beside the window, below it or off screen covers
/// nothing.
pub(crate) fn covered_height(keyboard: Rect, window_width: f32, window_height: f32) -> f32 {
    if keyboard.is_empty() || window_width <= 0. || window_height <= 0. {
        return 0.;
    }
    let left = keyboard.x.max(0.);
    let right = keyboard.max_x().min(window_width);
    if right <= left {
        return 0.;
    }
    (window_height - keyboard.y).clamp(0., window_height)
}

/// The room left between a revealed caret and the top of the keyboard: a
/// line or two of context, less in a short window.
pub(crate) fn caret_margin(visible_height: f32) -> f32 {
    (visible_height / 4.).clamp(0., 72.)
}

/// How far to scroll so a caret whose foot is at `caret_bottom` shows above
/// `visible_bottom` with `caret_margin` to spare: a negative scroll delta (the
/// text moves up), or 0 when the caret already shows. A caret above
/// `visible_top`, scrolled off the top, is left alone: the keyboard did not
/// hide it.
pub(crate) fn reveal_delta(caret_top: f32, caret_bottom: f32, visible_top: f32, visible_bottom: f32) -> f32 {
    if visible_bottom <= visible_top || caret_top < visible_top {
        return 0.;
    }
    let margin = caret_margin(visible_bottom - visible_top);
    let limit = visible_bottom - margin;
    if caret_bottom <= limit {
        return 0.;
    }
    // Never so far that the caret's top passes the top of the visible text.
    let wanted = caret_bottom - limit;
    let room = (caret_top - visible_top).max(0.);
    -wanted.min(room)
}

/// Whether the on-screen keyboard is held down for a text field that has the
/// focus. `dismiss_virtual_keyboard` (and the swipe that dismisses the
/// keyboard) holds it for the next field to take the text input: a document
/// that opens on iPad without a hardware keyboard keeps its editor focused,
/// for its shortcuts and its long press, with the keyboard down. A tap in
/// that text, a long press or `request_virtual_keyboard` lets it up again,
/// and so does another field taking the focus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum KeyboardHold<F> {
    #[default]
    Off,
    /// Held for the next field to take the text input.
    Next,
    /// Held for this field.
    Field(F),
}

impl<F: Copy + PartialEq> KeyboardHold<F> {
    /// The hold once `field` has the text input (as each frame reports it),
    /// and whether it keeps the keyboard down for that field.
    pub(crate) fn on_field(self, field: Option<F>) -> (Self, bool) {
        match (self, field) {
            (Self::Off, _) => (Self::Off, false),
            (Self::Next, Some(field)) => (Self::Field(field), true),
            (Self::Next, None) => (Self::Next, true),
            (Self::Field(held), Some(field)) if held != field => (Self::Off, false),
            (Self::Field(_), _) => (self, true),
        }
    }

    /// The hold after a tap that GPUI handled, and whether the tap lets the
    /// keyboard up. A tap in the held field's text lets it up. A hold still
    /// waiting for its field ends at any tap, so a field the person taps
    /// next is not held.
    pub(crate) fn on_tap(self, in_focused_text: bool) -> (Self, bool) {
        match self {
            Self::Off => (Self::Off, false),
            Self::Next => (Self::Off, false),
            Self::Field(_) if in_focused_text => (Self::Off, true),
            Self::Field(_) => (self, false),
        }
    }

    pub(crate) fn holds(self) -> bool {
        self != Self::Off
    }
}

/// Whether a tap GPUI handled reached the held field's text: the caret it
/// left sits within a line of the tap. A tap on a line puts the caret on it;
/// a tap in the gap between two blocks puts it on the nearer one, at most a
/// line away. A tap on a button above or beside the text leaves the caret
/// where it was, further off. `caret_top` and `caret_bottom` are the caret's
/// line, `slop` the least reach for a short line.
pub(crate) fn tap_reached_caret(caret_top: f32, caret_bottom: f32, tap_y: f32, slop: f32) -> bool {
    let reach = (caret_bottom - caret_top).max(slop);
    tap_y >= caret_top - reach && tap_y <= caret_bottom + reach
}

/// Whether a tap GPUI handled below the last line reached the text: the
/// caret now sits on the document's last line (`last_line_top` is the top
/// of the line the document ends on), as a tap in the empty page under a
/// short document leaves it, and the tap is under that line but not past
/// the bottom of the editor's area (`area_bottom`, when known). A tap on a
/// footer under the text leaves the caret where it was, so it counts only
/// if the caret was on the last line already. Notes raises its keyboard for
/// such a tap.
pub(crate) fn tap_below_last_line(
    caret_top: f32,
    caret_bottom: f32,
    last_line_top: f32,
    tap_y: f32,
    area_bottom: Option<f32>,
) -> bool {
    (caret_top - last_line_top).abs() <= 1.
        && tap_y > caret_bottom
        && area_bottom.is_none_or(|bottom| tap_y <= bottom)
}

/// The text a hardware key types into a focused field whose on-screen
/// keyboard is held down: its character, unless a command, control or
/// function modifier makes it a shortcut, or it types nothing visible.
pub(crate) fn typed_text(key_char: Option<&str>, shortcut_modifier: bool) -> Option<&str> {
    let text = key_char?;
    if shortcut_modifier || text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    // A 13-inch iPad Pro in portrait, and its docked keyboard.
    const SCREEN: Rect = Rect { x: 0., y: 0., width: 1032., height: 1376. };
    const DOCKED: Rect = Rect { x: 0., y: 970., width: 1032., height: 406. };

    #[test]
    fn a_docked_keyboard_takes_its_height_from_a_full_screen_window() {
        assert!(is_docked(DOCKED, SCREEN));
        assert_eq!(covered_height(DOCKED, 1032., 1376.), 406.);
    }

    #[test]
    fn a_floating_or_undocked_keyboard_takes_no_room() {
        // The small floating keyboard, anywhere on screen.
        let floating = Rect::new(356., 900., 320., 260.);
        assert!(!is_docked(floating, SCREEN));
        // An undocked or split keyboard moved up from the foot of the screen.
        let undocked = Rect::new(0., 600., 1032., 406.);
        assert!(!is_docked(undocked, SCREEN));
        // The hardware keyboard's shortcut bar, minimized to its button.
        let minimized = Rect::new(900., 1300., 110., 60.);
        assert!(!is_docked(minimized, SCREEN));
        // Nothing at all.
        assert!(!is_docked(Rect::default(), SCREEN));
    }

    #[test]
    fn the_shortcut_bar_and_a_keyboard_partly_off_screen_count_as_docked() {
        // A hardware keyboard: only the shortcut bar shows.
        let bar = Rect::new(0., 1321., 1032., 55.);
        assert!(is_docked(bar, SCREEN));
        assert_eq!(covered_height(bar, 1032., 1376.), 55.);
        // The whole keyboard frame, most of it below the screen.
        let below = Rect::new(0., 1321., 1032., 406.);
        assert!(is_docked(below, SCREEN));
        assert_eq!(covered_height(below, 1032., 1376.), 55.);
        // Sliding away: wholly below the window.
        assert_eq!(covered_height(Rect::new(0., 1376., 1032., 406.), 1032., 1376.), 0.);
    }

    #[test]
    fn landscape_and_rotation() {
        let screen = Rect::new(0., 0., 1376., 1032.);
        let keyboard = Rect::new(0., 642., 1376., 390.);
        assert!(is_docked(keyboard, screen));
        assert_eq!(covered_height(keyboard, 1376., 1032.), 390.);
    }

    #[test]
    fn stage_manager_counts_only_the_part_over_this_window() {
        // A window whose foot is 200 points above the keyboard's top, in the
        // window's coordinates: the keyboard starts below it.
        assert_eq!(covered_height(Rect::new(-120., 900., 1032., 406.), 700., 700.), 0.);
        // A window that reaches 150 points into the keyboard.
        assert_eq!(covered_height(Rect::new(-120., 550., 1032., 406.), 700., 700.), 150.);
        // A window beside the keyboard's span covers nothing (a second display).
        assert_eq!(covered_height(Rect::new(800., 300., 400., 406.), 700., 700.), 0.);
        // Never more than the window.
        assert_eq!(covered_height(Rect::new(0., -50., 1032., 2000.), 700., 700.), 700.);
    }

    #[test]
    fn a_caret_under_the_keyboard_scrolls_up_above_it() {
        // Visible text from 160 to 970: the caret's foot at 1200 is hidden.
        let delta = reveal_delta(1180., 1200., 160., 970.);
        let margin = caret_margin(970. - 160.);
        assert_eq!(margin, 72.);
        assert_eq!(delta, -(1200. - (970. - 72.)));
        // After that scroll the caret shows with the margin to spare.
        assert_eq!(1200. + delta, 970. - margin);
    }

    #[test]
    fn a_caret_that_shows_or_is_above_the_text_stays_put() {
        assert_eq!(reveal_delta(400., 420., 160., 970.), 0.);
        // Just inside the margin is fine.
        assert_eq!(reveal_delta(870., 898., 160., 970.), 0.);
        // Scrolled off the top: not the keyboard's doing.
        assert_eq!(reveal_delta(100., 120., 160., 970.), 0.);
        // No visible text at all.
        assert_eq!(reveal_delta(500., 520., 600., 600.), 0.);
    }

    #[test]
    fn a_tall_caret_keeps_its_top_in_view() {
        // A 450-point line (a picture) in 400 points of visible text: its
        // top stops at the top of the visible text.
        let delta = reveal_delta(450., 900., 100., 500.);
        assert_eq!(delta, -350.);
        assert_eq!(450. + delta, 100.);
    }

    #[test]
    fn a_hold_waits_for_the_field_that_opens() {
        let hold = KeyboardHold::<u32>::Next;
        // A frame with no text input yet keeps waiting.
        assert_eq!(hold.on_field(None), (KeyboardHold::Next, true));
        // The editor that opens takes the hold.
        let (hold, held) = hold.on_field(Some(7));
        assert_eq!((hold, held), (KeyboardHold::Field(7), true));
        // Every later frame of the same editor stays held, and so does a
        // dialog that takes the focus and gives it back.
        assert_eq!(hold.on_field(Some(7)), (hold, true));
        assert_eq!(hold.on_field(None), (hold, true));
    }

    #[test]
    fn another_field_ends_the_hold() {
        let hold = KeyboardHold::Field(7u32);
        assert_eq!(hold.on_field(Some(8)), (KeyboardHold::Off, false));
        assert_eq!(KeyboardHold::<u32>::Off.on_field(Some(7)), (KeyboardHold::Off, false));
    }

    #[test]
    fn a_typed_character_goes_into_held_text() {
        assert_eq!(typed_text(Some("a"), false), Some("a"));
        assert_eq!(typed_text(Some(" "), false), Some(" "));
        // Option types a character on a Mac keyboard too.
        assert_eq!(typed_text(Some("ƒ"), false), Some("ƒ"));
        // A shortcut, a key with no character, and control characters
        // (Return, Tab, Escape reach their bindings instead) type nothing.
        assert_eq!(typed_text(Some("f"), true), None);
        assert_eq!(typed_text(None, false), None);
        assert_eq!(typed_text(Some(""), false), None);
        assert_eq!(typed_text(Some("\n"), false), None);
        assert_eq!(typed_text(Some("\u{1b}"), false), None);
    }

    #[test]
    fn a_tap_between_blocks_reaches_the_caret_the_editor_placed() {
        // A heading's line, 143 to 193: a tap on it, or in the gap under it
        // that put the caret at its end, reaches the text.
        assert!(tap_reached_caret(143., 193., 160., 6.));
        assert!(tap_reached_caret(143., 193., 207., 6.));
        // A toolbar button above the heading does not.
        assert!(!tap_reached_caret(143., 193., 90., 6.));
        // A body line of 22 points reaches a line's height above and below.
        assert!(tap_reached_caret(240., 262., 280., 6.));
        assert!(!tap_reached_caret(240., 262., 300., 6.));
        // A line with no height still reaches the slop.
        assert!(tap_reached_caret(240., 240., 245., 6.));
        assert!(!tap_reached_caret(240., 240., 250., 6.));
    }

    #[test]
    fn a_tap_under_the_last_line_reaches_the_text() {
        // A short document's last line is 225 to 253; the editor ends at 1376.
        assert!(tap_below_last_line(225., 253., 225., 649., Some(1376.)));
        // Not with the caret on an earlier line (a tap on a footer leaves it there).
        assert!(!tap_below_last_line(160., 190., 225., 649., Some(1376.)));
        // Not above the caret's line, nor past the editor.
        assert!(!tap_below_last_line(225., 253., 225., 240., Some(1376.)));
        assert!(!tap_below_last_line(225., 253., 225., 1380., Some(1376.)));
        // With no editor bounds, the whole space under the line.
        assert!(tap_below_last_line(225., 253., 225., 1380., None));
    }

    #[test]
    fn a_tap_in_the_text_lets_the_keyboard_up() {
        let hold = KeyboardHold::Field(7u32);
        assert_eq!(hold.on_tap(true), (KeyboardHold::Off, true));
        // A tap elsewhere (a toolbar button, the rail) keeps it down.
        assert_eq!(hold.on_tap(false), (hold, false));
        // A hold that never found its field ends at the next tap.
        assert_eq!(KeyboardHold::<u32>::Next.on_tap(false), (KeyboardHold::Off, false));
        assert!(!KeyboardHold::<u32>::Off.holds());
        assert!(hold.holds());
    }
}
