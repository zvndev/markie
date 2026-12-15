//! Markie patch: iOS text selection.
//!
//! UIKit draws iOS selection (the loupe, the handles, the highlight and the
//! edit menu) through a `UITextInteraction` on the Metal view, with the hidden
//! `TextInputView` as its `UITextInput`. Its geometry comes from GPUI's input
//! handler: `bounds_for_range`, `selection_bounds_for_range`,
//! `character_index_for_point` and the selected range.
//!
//! GPUI keeps its own touch recognizer for taps and pans. The two must not
//! fight, so UIKit's text gestures only begin inside the focused input's
//! element, and a single tap only goes to UIKit when it lands on the selection
//! or the caret (to show the edit menu). Every other tap places the caret in
//! GPUI, and a drag that is not a long press or a handle drag still scrolls.
//!
//! The edit menu's Cut, Copy, Paste and Select All are sent to GPUI as the
//! keystrokes the focused view binds them to, so each editor's own actions
//! run, the same as on the Mac.

use gpui::{
    Bounds, DispatchEventResult, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, PlatformInputHandler, Point, point, px,
};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_ui_kit::{
    UIEditMenuConfiguration, UIEditMenuInteraction, UIGestureRecognizer, UILongPressGestureRecognizer, UITapGestureRecognizer, UITextInteraction,
    UITextInteractionMode, UIView,
};
use std::ops::Range;

use super::text_input::TextInputView;

/// How far above or below a line a finger may land and still be on it.
const LINE_SLOP: Pixels = px(6.);
/// How far around the caret a tap still counts as a tap on the caret.
const CARET_SLOP: Pixels = px(16.);
/// How far around the selected text a touch still lands on it.
const SELECTION_SLOP: Pixels = px(4.);
/// How far past a selection end its handle reaches: the knob sits above
/// the start and below the end.
const HANDLE_SLOP: Pixels = px(28.);
/// How far either side of a selection end its handle reaches.
const HANDLE_WIDTH: Pixels = px(16.);
/// How far a long press may wander and still select the word it started on.
pub(super) const LOUPE_SLOP: Pixels = px(10.);

/// An edit menu command, routed to GPUI as a keystroke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditCommand {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

impl EditCommand {
    fn key(self) -> &'static str {
        match self {
            EditCommand::Cut => "x",
            EditCommand::Copy => "c",
            EditCommand::Paste => "v",
            EditCommand::SelectAll => "a",
        }
    }

    /// The keystrokes to try, in order. Markie's editors bind Command, as on
    /// the Mac; gpui-base binds Control on every platform but the Mac.
    pub(super) fn events(self) -> [(PlatformInput, PlatformInput); 2] {
        let key = |modifiers: Modifiers| Keystroke {
            modifiers,
            key: self.key().into(),
            key_char: None,
        };
        [Modifiers::command(), Modifiers::control()].map(|modifiers| {
            (
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: key(modifiers),
                    is_held: false,
                    prefer_character_input: false,
                }),
                PlatformInput::KeyUp(KeyUpEvent {
                    keystroke: key(modifiers),
                }),
            )
        })
    }
}

/// Whether a dispatched keystroke reached a binding.
pub(super) fn handled(result: Option<DispatchEventResult>) -> bool {
    result.is_some_and(|result| !result.propagate || result.default_prevented)
}

/// The press and release of a tap at `position`, for GPUI's mouse listeners.
pub(super) fn tap_events(position: Point<Pixels>) -> [PlatformInput; 2] {
    [
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }),
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
        }),
    ]
}

/// Adds UIKit's editable text interaction to `view`, driven by `text_input`.
pub(super) fn install(
    view: &UIView,
    text_input: &TextInputView,
    main_thread: MainThreadMarker,
) -> Retained<UITextInteraction> {
    let interaction =
        UITextInteraction::textInteractionForMode(UITextInteractionMode::Editable, main_thread);
    // SAFETY: `TextInputView` implements `UITextInput`.
    unsafe { interaction.setTextInput(Some(text_input)) };
    view.addInteraction(ProtocolObject::from_ref(&*interaction));
    interaction
}

/// Watches UIKit's long-press loupe, so a press that does not move can
/// select a word (`MetalView::handleTextLoupe:`).
pub(super) fn observe_loupe(view: &UIView, action: objc2::runtime::Sel) {
    let Some(recognizers) = view.gestureRecognizers() else { return };
    for recognizer in recognizers.iter() {
        let name = recognizer.name().map(|name| name.to_string()).unwrap_or_default();
        if name == "UITextInteractionNameInteractiveRefinement" {
            // SAFETY: the view implements the action and owns the recognizer.
            unsafe { recognizer.addTarget_action(view, action) };
        }
    }
}

/// An edit menu for a selection made outside UIKit's own gestures. Its
/// commands come from the first responder (`TextInputView`).
pub(super) fn install_edit_menu(view: &UIView, main_thread: MainThreadMarker) -> Retained<UIEditMenuInteraction> {
    let menu = UIEditMenuInteraction::initWithDelegate(UIEditMenuInteraction::alloc(main_thread), None);
    view.addInteraction(ProtocolObject::from_ref(&*menu));
    menu
}

pub(super) fn present_edit_menu(menu: &UIEditMenuInteraction, selection: objc2_core_foundation::CGRect) {
    let point = objc2_core_foundation::CGPoint::new(selection.origin.x + selection.size.width / 2., selection.origin.y);
    let configuration = unsafe { UIEditMenuConfiguration::configurationWithIdentifier_sourcePoint(None, point, menu.mtm()) };
    menu.presentEditMenuWithConfiguration(&configuration);
}

/// Whether `recognizer` belongs to UIKit's text interaction rather than to
/// GPUI's own scroll and back recognizers or another interaction.
pub(super) fn is_text_gesture(recognizer: &UIGestureRecognizer) -> bool {
    // UIKit names its text gestures (`UITextInteractionNameSingleTap`,
    // `...LongPress`, `...RangeAdjustment` and so on) and gives them classes
    // with "Text" or "Loupe" in their names.
    let name = recognizer.name().map(|name| name.to_string()).unwrap_or_default();
    let class = recognizer.class().name().to_string_lossy().into_owned();
    name.starts_with("UITextInteraction") || class.contains("Text") || class.contains("Loupe")
}

/// What kind of text gesture is about to begin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextGesture {
    /// A single tap: UIKit moves the caret or toggles the edit menu.
    Tap,
    /// A long press or a double tap: UIKit selects a word.
    Select,
    /// Anything else: the handles, the loupe drag.
    Other,
}

pub(super) fn classify(recognizer: &UIGestureRecognizer) -> TextGesture {
    // UITextInteraction's taps are private recognizers, not UITapGestureRecognizer.
    let name = recognizer.name().map(|name| name.to_string()).unwrap_or_default();
    if name == "UITextInteractionNameSingleTap" {
        return TextGesture::Tap;
    }
    if name.contains("DoubleTap") || name.contains("TripleTap") {
        return TextGesture::Select;
    }
    if let Some(tap) = recognizer.downcast_ref::<UITapGestureRecognizer>() {
        return if tap.numberOfTapsRequired() == 1 {
            TextGesture::Tap
        } else {
            TextGesture::Select
        };
    }
    if recognizer.downcast_ref::<UILongPressGestureRecognizer>().is_some() {
        return TextGesture::Select;
    }
    TextGesture::Other
}

/// What the focused input handler has under a point.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TextHit {
    /// The text offset nearest the point, on the line under it.
    pub(super) offset: Option<usize>,
    pub(super) selection: Range<usize>,
    /// The caret, when the selection is empty.
    pub(super) caret: Option<Bounds<Pixels>>,
    /// Whether the point is on the selected text or one of its handles.
    pub(super) on_selection: bool,
}

/// The focused handler's text under `point`, or `None` when the point is not
/// inside the focused input's element.
pub(super) fn hit_test(handler: &mut PlatformInputHandler, point: Point<Pixels>) -> Option<TextHit> {
    if !handler.query_accepts_focused_text_input() {
        return None;
    }
    // Editors that expose only their focused paragraph report its bounds, so a
    // handle knob or the caret can sit just outside them.
    let inside = handler.element_bounds().is_some_and(|bounds| bounds.contains(&point));
    let selection = handler.selected_text_range(false)?.range;
    let caret = selection
        .is_empty()
        .then(|| handler.bounds_for_range(selection.clone()))
        .flatten();
    let on_selection = !selection.is_empty() && {
        let rects = handler.selection_bounds_for_range(selection.clone());
        let start = handler.bounds_for_range(selection.start..selection.start);
        let end = handler.bounds_for_range(selection.end..selection.end);
        rects.iter().any(|rect| rect.dilate(SELECTION_SLOP).contains(&point))
            || start.is_some_and(|caret| handle_reach(caret, true).contains(&point))
            || end.is_some_and(|caret| handle_reach(caret, false).contains(&point))
    };
    let near_caret = caret.is_some_and(|caret| caret.dilate(CARET_SLOP).contains(&point));
    if !inside && !on_selection && !near_caret {
        return None;
    }
    // Editors that expose only the focused paragraph answer with the nearest
    // offset in that paragraph, even for a point in another one. Only an
    // offset whose line is under the finger counts.
    let offset = handler.character_index_for_point(point).filter(|&offset| {
        handler
            .bounds_for_range(offset..offset)
            .is_some_and(|line| on_line(line, point))
    });
    Some(TextHit {
        offset,
        selection,
        caret,
        on_selection,
    })
}

/// Where a finger lands on a selection handle: its caret line and the knob,
/// above the start or below the end.
fn handle_reach(caret: Bounds<Pixels>, start: bool) -> Bounds<Pixels> {
    let top = if start { caret.top() - HANDLE_SLOP } else { caret.top() };
    let bottom = if start { caret.bottom() } else { caret.bottom() + HANDLE_SLOP };
    Bounds::from_corners(
        point(caret.left() - HANDLE_WIDTH, top),
        point(caret.right() + HANDLE_WIDTH, bottom),
    )
}

fn on_line(line: Bounds<Pixels>, point: Point<Pixels>) -> bool {
    point.y >= line.top() - LINE_SLOP && point.y <= line.bottom() + LINE_SLOP
}

/// Whether a single tap belongs to UIKit: on the selection, or on the caret.
pub(super) fn tap_is_for_uikit(hit: &TextHit, point: Point<Pixels>) -> bool {
    if !hit.selection.is_empty() {
        return hit
            .offset
            .is_some_and(|offset| hit.selection.start <= offset && offset <= hit.selection.end);
    }
    hit.caret.is_some_and(|caret| caret.dilate(CARET_SLOP).contains(&point))
}
