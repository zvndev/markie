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
use objc2::{MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSString};
use objc2_ui_kit::{
    UICommand, UIEditMenuConfiguration, UIEditMenuInteraction, UIEditMenuInteractionDelegate,
    UIGestureRecognizer, UILongPressGestureRecognizer, UIMenu, UIMenuElement, UIMenuIdentifier,
    UIMenuOptions, UITapGestureRecognizer, UITextInteraction, UITextInteractionMode, UIView,
};
use std::ops::Range;

use crate::selection_support::{self, MenuGroup};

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
    /// the Mac, and so does gpui-base on iOS since lane H (vendor/README.md);
    /// Control stays as a fallback.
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
        super::trace::trace!(
            "recognizer {name:?} {}",
            recognizer.class().name().to_string_lossy()
        );
        if name == "UITextInteractionNameInteractiveRefinement" {
            // SAFETY: the view implements the action and owns the recognizer.
            unsafe { recognizer.addTarget_action(view, action) };
        }
    }
}

/// Markie patch (lane G, ENG-9434): whether a text gesture can drag the
/// selection or the caret: the handles and the loupe, not the taps.
pub(super) fn drags_text(recognizer: &UIGestureRecognizer) -> bool {
    let name = recognizer.name().map(|name| name.to_string()).unwrap_or_default();
    is_text_gesture(recognizer)
        && recognizer.downcast_ref::<UITapGestureRecognizer>().is_none()
        && !name.contains("Tap")
}

/// An edit menu for a selection made outside UIKit's own gestures. Its
/// commands come from the first responder (`TextInputView`). The delegate
/// puts them in the order iOS text views use; the interaction holds it
/// weakly, so the caller keeps it.
pub(super) fn install_edit_menu(
    view: &UIView,
    main_thread: MainThreadMarker,
) -> (Retained<UIEditMenuInteraction>, Retained<EditMenuDelegate>) {
    let delegate = EditMenuDelegate::new(main_thread);
    let menu = UIEditMenuInteraction::initWithDelegate(
        UIEditMenuInteraction::alloc(main_thread),
        Some(ProtocolObject::from_ref(&*delegate)),
    );
    view.addInteraction(ProtocolObject::from_ref(&*menu));
    (menu, delegate)
}

define_class!(
    // Markie patch (lane G, ENG-9434): orders the edit menu this window presents.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUIEditMenuDelegate"]
    pub(super) struct EditMenuDelegate;

    unsafe impl NSObjectProtocol for EditMenuDelegate {}

    unsafe impl UIEditMenuInteractionDelegate for EditMenuDelegate {
        #[unsafe(method_id(editMenuInteraction:menuForConfiguration:suggestedActions:))]
        fn menu_for_configuration(
            &self,
            _interaction: &UIEditMenuInteraction,
            _configuration: &UIEditMenuConfiguration,
            suggested: &NSArray<UIMenuElement>,
        ) -> Option<Retained<UIMenu>> {
            Some(ordered_edit_menu(suggested, self.mtm()))
        }
    }
);

impl EditMenuDelegate {
    fn new(main_thread: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main_thread).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

/// Markie patch (lane G, ENG-9434): UIKit's suggested edit menu in the order
/// iOS text views use. UIKit suggests Cut, Copy, Paste and Select All as one
/// group and puts Look Up, Translate and Share on the menu's second page;
/// iOS apps show Cut, Copy, Paste, Replace, Look Up, Translate, Search Web
/// and Share first. See `selection_support::MenuGroup`.
pub(super) fn ordered_edit_menu(suggested: &NSArray<UIMenuElement>, main_thread: MainThreadMarker) -> Retained<UIMenu> {
    super::trace::trace!("edit menu suggested: {}", describe_menu(suggested));
    let mut entries = Vec::new();
    for element in suggested.iter() {
        collect_menu(&element, MenuGroup::Other, &mut entries);
    }
    let groups: Vec<Retained<UIMenuElement>> = selection_support::group_entries(entries)
        .into_iter()
        .map(|(_, items)| {
            let items = NSArray::from_retained_slice(&items);
            let group = UIMenu::menuWithTitle_image_identifier_options_children(
                &NSString::new(),
                None,
                None,
                UIMenuOptions::DisplayInline,
                &items,
                main_thread,
            );
            group.into_super()
        })
        .collect();
    let menu = UIMenu::menuWithChildren(&NSArray::from_retained_slice(&groups), main_thread);
    super::trace::trace!("edit menu ordered: {}", describe_menu(&menu.children()));
    menu
}

/// The group a top-level system menu belongs in, by its identifier.
fn identifier_group(identifier: &UIMenuIdentifier) -> Option<MenuGroup> {
    use objc2_ui_kit::{UIMenuLookup, UIMenuReplace, UIMenuShare, UIMenuStandardEdit};
    // SAFETY: UIKit's menu identifier constants are immutable strings.
    let known = unsafe {
        [
            (UIMenuStandardEdit, MenuGroup::Edit),
            (UIMenuReplace, MenuGroup::Replace),
            (UIMenuLookup, MenuGroup::LookUp),
            (UIMenuShare, MenuGroup::Share),
        ]
    };
    known
        .into_iter()
        .find(|(id, _)| id.isEqualToString(identifier))
        .map(|(_, group)| group)
}

/// Flattens inline groups into their entries. A submenu shown as its own
/// entry (AutoFill, Format) stays whole and goes after Share, as in iOS
/// text views.
fn collect_menu(element: &UIMenuElement, inherited: MenuGroup, out: &mut Vec<(MenuGroup, Retained<UIMenuElement>)>) {
    if let Some(menu) = element.downcast_ref::<UIMenu>() {
        let known = identifier_group(&menu.identifier());
        if menu.options().contains(UIMenuOptions::DisplayInline) {
            let group = known.unwrap_or(inherited);
            for child in menu.children().iter() {
                collect_menu(&child, group, out);
            }
        } else {
            out.push((known.unwrap_or(MenuGroup::Other), element.retain()));
        }
        return;
    }
    let group = element
        .downcast_ref::<UICommand>()
        // SAFETY: reading a command's selector has no side effects.
        .and_then(|command| unsafe { command.action() }.name().to_str().ok().and_then(selection_support::command_group))
        .unwrap_or(inherited);
    out.push((group, element.retain()));
}

/// A one-line picture of a menu, for the trace.
fn describe_menu(elements: &NSArray<UIMenuElement>) -> String {
    let mut out = Vec::new();
    for element in elements.iter() {
        if let Some(menu) = element.downcast_ref::<UIMenu>() {
            out.push(format!(
                "[{} inline={} {}]",
                menu.identifier(),
                menu.options().contains(UIMenuOptions::DisplayInline),
                describe_menu(&menu.children())
            ));
        } else if let Some(command) = element.downcast_ref::<UICommand>() {
            // SAFETY: reading a command's selector has no side effects.
            let action = unsafe { command.action() };
            out.push(format!("{}({})", command.title(), action.name().to_string_lossy()));
        } else {
            out.push(format!("{}", element.title()));
        }
    }
    out.join(" ")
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
        // Markie patch (lane H, ENG-9447): a selection with no rects (a
        // picture selected on its own, which draws its own frame and resize
        // corners) gets no UIKit handles, so nothing near it is UIKit's.
        !rects.is_empty() && {
            let start = handler.bounds_for_range(selection.start..selection.start);
            let end = handler.bounds_for_range(selection.end..selection.end);
            rects.iter().any(|rect| rect.dilate(SELECTION_SLOP).contains(&point))
                || start.is_some_and(|caret| handle_reach(caret, true).contains(&point))
                || end.is_some_and(|caret| handle_reach(caret, false).contains(&point))
        }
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

/// Markie patch (lane K): whether the caret sits within a line of `point`,
/// inside the editor's width, as after a tap in the text, or in the gap
/// between two of its blocks, placed it there (`tap_reached_caret`); or the
/// tap was in the empty page under the last line and left the caret on it
/// (`tap_below_last_line`). None when there is a selection, not a caret, or
/// the editor gives no caret bounds.
pub(super) fn caret_near_tap(handler: &mut PlatformInputHandler, point: Point<Pixels>) -> Option<bool> {
    let selection = handler.selected_text_range(false)?.range;
    if !selection.is_empty() {
        return None;
    }
    let caret = handler.bounds_for_range(selection.clone())?;
    let element = handler.element_bounds();
    let across = element.is_none_or(|bounds| point.x >= bounds.left() && point.x <= bounds.right());
    let tap_y = f32::from(point.y);
    let (caret_top, caret_bottom) = (f32::from(caret.top()), f32::from(caret.bottom()));
    let near = crate::keyboard_support::tap_reached_caret(caret_top, caret_bottom, tap_y, f32::from(LINE_SLOP));
    // Where the document ends, only for a tap under the caret's line: a far
    // end may not be laid out, and asking costs a lookup.
    let below = across && !near && tap_y > caret_bottom && {
        let last_line = super::text_input::document_range(handler)
            .and_then(|document| handler.bounds_for_range(document.end..document.end));
        super::trace::trace!("tap under the caret's line, the document's last line at {:?}", last_line.map(|line| f32::from(line.top())));
        last_line.is_some_and(|line| {
            crate::keyboard_support::tap_below_last_line(
                caret_top,
                caret_bottom,
                f32::from(line.top()),
                tap_y,
                element.map(|bounds| f32::from(bounds.bottom())),
            )
        })
    };
    super::trace::trace!(
        "tap check: tap {point:?}, caret {caret_top}..{caret_bottom} at {}, element {element:?}, near {near}, below the last line {below}",
        selection.start,
    );
    Some(across && (near || below))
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
