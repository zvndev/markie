use super::text_selection::EditCommand;
use super::window::{IosWindowState, PressPhase, WindowReference, presses_for_uikit};
// Markie patch (lane K).
use crate::keyboard_support::KeyboardHold;
use gpui::{
    Autocapitalize, PlatformInputHandler, TextInputAction, TextInputConfiguration,
    TextInputStateChange, px,
};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSAttributedStringKey, NSComparisonResult, NSCopying, NSDictionary,
    NSObjectNSDelayedPerforming, NSObjectProtocol, NSRange, NSSet, NSString,
};
use objc2_ui_kit::*;
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
};

struct TextPositionIvars {
    offset: usize,
    session: Rc<()>,
}

define_class!(
    #[unsafe(super = UITextPosition)]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUITextPosition"]
    #[ivars = TextPositionIvars]
    struct TextPosition;
    unsafe impl NSObjectProtocol for TextPosition {}
);

impl TextPosition {
    fn new(
        offset: usize,
        session: Rc<()>,
        main_thread: MainThreadMarker,
    ) -> Retained<UITextPosition> {
        let this = Self::alloc(main_thread).set_ivars(TextPositionIvars { offset, session });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.into_super()
    }
}

struct TextRangeIvars {
    range: Range<usize>,
    session: Rc<()>,
}

define_class!(
    #[unsafe(super = UITextRange)]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUITextRange"]
    #[ivars = TextRangeIvars]
    struct TextRange;
    unsafe impl NSObjectProtocol for TextRange {}
    impl TextRange {
        #[unsafe(method_id(start))]
        fn start(&self) -> Retained<UITextPosition> {
            TextPosition::new(self.ivars().range.start, self.ivars().session.clone(), self.mtm())
        }
        #[unsafe(method_id(end))]
        fn end(&self) -> Retained<UITextPosition> {
            TextPosition::new(self.ivars().range.end, self.ivars().session.clone(), self.mtm())
        }
        #[unsafe(method(isEmpty))]
        fn is_empty(&self) -> bool { self.ivars().range.is_empty() }
    }
);

impl TextRange {
    fn new(
        range: Range<usize>,
        session: Rc<()>,
        main_thread: MainThreadMarker,
    ) -> Retained<UITextRange> {
        let this = Self::alloc(main_thread).set_ivars(TextRangeIvars { range, session });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.into_super()
    }
}

struct SelectionRectIvars {
    rect: CGRect,
    contains_start: bool,
    contains_end: bool,
}

define_class!(
    #[unsafe(super = UITextSelectionRect)]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUITextSelectionRect"]
    #[ivars = SelectionRectIvars]
    struct SelectionRect;
    unsafe impl NSObjectProtocol for SelectionRect {}
    impl SelectionRect {
        #[unsafe(method(rect))]
        fn rect(&self) -> CGRect { self.ivars().rect }
        #[unsafe(method(containsStart))]
        fn contains_start(&self) -> bool { self.ivars().contains_start }
        #[unsafe(method(containsEnd))]
        fn contains_end(&self) -> bool { self.ivars().contains_end }
        #[unsafe(method(isVertical))]
        fn is_vertical(&self) -> bool { false }
        #[unsafe(method(writingDirection))]
        fn writing_direction(&self) -> NSWritingDirection { NSWritingDirection::Natural }
    }
);

pub(super) struct TextInputIvars {
    window: WindowReference,
    input_field: Cell<Option<gpui::FocusId>>,
    session: RefCell<Rc<()>>,
    configuration: RefCell<TextInputConfiguration>,
    delegate: RefCell<Weak<ProtocolObject<dyn UITextInputDelegate>>>,
    marked_style: RefCell<Option<Retained<NSDictionary<NSAttributedStringKey, AnyObject>>>>,
    keyboard_desired: Cell<bool>,
    keyboard_eligible: Cell<bool>,
    reconciling_responder: Cell<bool>,
    update_pending: Cell<bool>,
    configuration_changed: Cell<bool>,
    selection_changed: Cell<bool>,
    content_changed: Cell<bool>,
    native_edit: Cell<bool>,
    /// Markie patch (lane G): the selection, text length and selection
    /// geometry UIKit was last told about, and whether a check is queued.
    /// GPUI views move the caret on a tap or a key without telling the
    /// platform, so each frame is compared with this (`syncTextState`).
    known_state: RefCell<Option<KnownState>>,
    sync_pending: Cell<bool>,
    /// A native edit changed the state; the next check records it silently.
    absorb_sync: Cell<bool>,
    /// Markie patch (lane K): the keyboard held down for a focused field
    /// (`hold_keyboard`).
    keyboard_hold: Cell<KeyboardHold<gpui::FocusId>>,
    /// Markie patch (lane K): how many holds `hold_keyboard` has started, so
    /// a tap can tell whether its own handling started one.
    keyboard_holds: Cell<u64>,
}

/// Markie patch (lane G): what UIKit knows about the focused text.
#[derive(Clone, Debug, PartialEq)]
struct KnownState {
    selection: Range<usize>,
    length: usize,
    /// The selection's first rectangle, rounded, while text is selected: it
    /// moves when the text scrolls, and UIKit's highlight must follow.
    geometry: Option<(i32, i32, i32, i32)>,
}

define_class!(
    #[unsafe(super = UIView)]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUITextInputView"]
    #[ivars = TextInputIvars]
    pub(super) struct TextInputView;

    unsafe impl NSObjectProtocol for TextInputView {}

    impl TextInputView {
        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            self.ivars().keyboard_desired.get()
                && self.ivars().keyboard_eligible.get()
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            let was_first_responder = self.isFirstResponder();
            let resigned: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if resigned && was_first_responder && !self.ivars().reconciling_responder.get() {
                // UIKit can end native editing or transfer it to another view
                // without changing GPUI focus. A repaint must not reclaim it.
                self.ivars().keyboard_desired.set(false);
                self.ivars().keyboard_eligible.set(false);
            }
            resigned
        }

        #[unsafe(method(reconcileTextInput))]
        fn reconcile_text_input(&self) {
            self.ivars().update_pending.set(false);
            let eligible = self.ivars().keyboard_desired.get()
                && self.with_handler(|handler| {
                    if !handler.query_accepts_focused_text_input() { return false; }
                    let Some(document) = document_range(handler) else { return false; };
                    handler.selected_text_range(false)
                        .is_some_and(|selection| contains_range(&document, &selection.range))
                }).unwrap_or(false);
            self.ivars().keyboard_eligible.set(eligible);
            if self.canBecomeFirstResponder() {
                if !self.isFirstResponder() { self.becomeFirstResponder(); }
            } else if self.isFirstResponder() {
                let previous = self.ivars().reconciling_responder.replace(true);
                self.resignFirstResponder();
                self.ivars().reconciling_responder.set(previous);
            }
            // Markie patch: when no text is being edited, the Metal view takes
            // the hardware keyboard.
            self.ivars().window.with_window(IosWindowState::claim_keyboard_focus);
            if self.ivars().configuration_changed.replace(false) && self.isFirstResponder() {
                self.reloadInputViews();
            }
            let content_changed = self.ivars().content_changed.replace(false);
            let selection_changed = self.ivars().selection_changed.replace(false);
            if content_changed || selection_changed {
                if let Some(delegate) = self.inputDelegate() {
                    let input = Some(ProtocolObject::from_ref(self));
                    // GPUI only reports post-edit invalidation. Defer until its
                    // Window borrow is released before UIKit queries the handler.
                    if content_changed { delegate.textWillChange(input); }
                    delegate.selectionWillChange(input);
                    delegate.selectionDidChange(input);
                    if content_changed { delegate.textDidChange(input); }
                }
            }
        }

        // Markie patch (lane G): tells UIKit about selection, text and
        // scroll changes GPUI made on its own, so its highlight and handles
        // never stay where the selection was.
        #[unsafe(method(syncTextState))]
        fn sync_text_state(&self) {
            self.ivars().sync_pending.set(false);
            if self.ivars().native_edit.get() {
                return;
            }
            let started = std::time::Instant::now();
            let state = self.snapshot();
            super::trace::trace!("sync snapshot took {:.3} ms", started.elapsed().as_secs_f64() * 1000.0);
            let previous = self.ivars().known_state.replace(state.clone());
            if self.ivars().absorb_sync.replace(false) {
                return;
            }
            let (Some(previous), Some(state)) = (previous, state) else { return; };
            if previous == state {
                return;
            }
            super::trace::trace!("sync: {previous:?} -> {state:?}");
            if previous.length != state.length {
                self.ivars().content_changed.set(true);
            }
            self.ivars().selection_changed.set(true);
            self.refresh_keyboard();
        }

        // Markie patch: the edit menu (text_selection.rs). UIKit offers the
        // commands the first responder can perform.
        #[unsafe(method(canPerformAction:withSender:))]
        fn can_perform_action(&self, action: Sel, sender: Option<&AnyObject>) -> bool {
            match edit_command(action) {
                Some(command) => self.can_perform(command),
                None => unsafe { msg_send![super(self), canPerformAction: action, withSender: sender] },
            }
        }
        #[unsafe(method(cut:))]
        fn cut(&self, _sender: Option<&AnyObject>) { self.perform(EditCommand::Cut); }
        #[unsafe(method(copy:))]
        fn copy_selection(&self, _sender: Option<&AnyObject>) { self.perform(EditCommand::Copy); }
        #[unsafe(method(paste:))]
        fn paste(&self, _sender: Option<&AnyObject>) { self.perform(EditCommand::Paste); }
        #[unsafe(method(selectAll:))]
        fn select_all(&self, _sender: Option<&AnyObject>) { self.perform(EditCommand::SelectAll); }

        // Markie patch: GPUI draws the caret, so UIKit's own stays clear.
        // UIKit still draws the selection, its handles and the loupe.
        #[unsafe(method_id(insertionPointColor))]
        fn insertion_point_color(&self) -> Retained<UIColor> { UIColor::clearColor() }
    }

    // Markie patch: hardware keys. While this view edits text it is the
    // first responder, so its presses go to GPUI first. UIKit's text system
    // inserts only the presses GPUI leaves, so typed text arrives once.
    impl TextInputView {
        #[unsafe(method(pressesBegan:withEvent:))]
        fn presses_began(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if let Some(rest) = presses_for_uikit(&self.ivars().window, presses, PressPhase::Began) {
                unsafe { let _: () = msg_send![super(self), pressesBegan: &*rest, withEvent: event]; }
            }
        }

        #[unsafe(method(pressesEnded:withEvent:))]
        fn presses_ended(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if let Some(rest) = presses_for_uikit(&self.ivars().window, presses, PressPhase::Ended) {
                unsafe { let _: () = msg_send![super(self), pressesEnded: &*rest, withEvent: event]; }
            }
        }

        #[unsafe(method(pressesCancelled:withEvent:))]
        fn presses_cancelled(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            if let Some(rest) = presses_for_uikit(&self.ivars().window, presses, PressPhase::Ended) {
                unsafe { let _: () = msg_send![super(self), pressesCancelled: &*rest, withEvent: event]; }
            }
        }
    }

    unsafe impl UIKeyInput for TextInputView {
        #[unsafe(method(hasText))]
        fn has_text(&self) -> bool {
            self.document_range().is_some_and(|range| !range.is_empty())
        }
        #[unsafe(method(insertText:))]
        fn insert_text(&self, text: &NSString) {
            let text = text.to_string();
            let started = std::time::Instant::now();
            // Markie patch (ENG-9513): a tap still held by UIKit lands first.
            self.ivars().window.with_window(IosWindowState::release_lifted_tap);
            // Markie patch (lane H): Return and Tab from the on-screen
            // keyboard are those keys (window.rs `type_key`), and type nothing,
            // as on the Mac; unless an input method is composing, or the text
            // is a hardware press GPUI already passed on.
            if let Some(key) = self.typed_key(crate::keys::text_key(&text)) {
                self.ivars().window.with_window(|window| window.type_key(key));
            } else {
                self.edit(|handler| handler.replace_text_in_range(None, &text));
            }
            super::trace::trace!("insertText {text:?} took {:.3} ms", started.elapsed().as_secs_f64() * 1000.0);
        }
        #[unsafe(method(deleteBackward))]
        fn delete_backward(&self) {
            self.ivars().window.with_window(IosWindowState::release_lifted_tap);
            // Markie patch (lane H): the on-screen Delete is the Backspace key
            // first, as on the Mac, so the editors' Backspace bindings run
            // (list and quote markup, cells). What GPUI leaves is deleted here.
            if let Some(key) = self.typed_key(Some("backspace")) {
                self.collapse_keyboard_selection();
                if self.ivars().window.with_window(|window| window.type_key(key)).unwrap_or(false) {
                    return;
                }
            }
            self.edit(|handler| {
                let Some(selection) = handler.selected_text_range(false) else { return; };
                let mut range = selection.range;
                if range.is_empty() {
                    let start = handler.text_input_editable_range().map_or(0, |range| range.start);
                    if range.start <= start { return; }
                    // Markie patch (lane G): read a few characters back, not
                    // the whole document before the caret.
                    let near = range.start.saturating_sub(COMPOSED_WINDOW).max(start);
                    let (base, text) = match read_text(handler, near..range.start) {
                        Some(text) => (near, text),
                        None => {
                            let Some(text) = read_text(handler, start..range.start) else { return; };
                            (start, text)
                        }
                    };
                    let Some(character) = composed_character_range(&text, text.length().saturating_sub(1)) else { return; };
                    range.start = base + character.start;
                }
                if allowed_range(handler, &range) {
                    handler.replace_text_in_range(Some(range), "");
                }
            });
        }
    }

    unsafe impl UITextInputTraits for TextInputView {
        #[unsafe(method(keyboardType))]
        fn keyboard_type(&self) -> UIKeyboardType { UIKeyboardType::Default }
        #[unsafe(method(autocorrectionType))]
        fn autocorrection_type(&self) -> UITextAutocorrectionType {
            if self.ivars().configuration.borrow().autocorrect { UITextAutocorrectionType::Yes } else { UITextAutocorrectionType::No }
        }
        #[unsafe(method(autocapitalizationType))]
        fn autocapitalization_type(&self) -> UITextAutocapitalizationType {
            match self.ivars().configuration.borrow().autocapitalize {
                Autocapitalize::None => UITextAutocapitalizationType::None,
                Autocapitalize::Words => UITextAutocapitalizationType::Words,
                Autocapitalize::Sentences => UITextAutocapitalizationType::Sentences,
                Autocapitalize::Characters => UITextAutocapitalizationType::AllCharacters,
            }
        }
        #[unsafe(method(spellCheckingType))]
        fn spell_checking_type(&self) -> UITextSpellCheckingType {
            if self.ivars().configuration.borrow().suggestions { UITextSpellCheckingType::Yes } else { UITextSpellCheckingType::No }
        }
        #[unsafe(method(inlinePredictionType))]
        fn inline_prediction_type(&self) -> UITextInlinePredictionType {
            if self.ivars().configuration.borrow().suggestions { UITextInlinePredictionType::Yes } else { UITextInlinePredictionType::No }
        }
        #[unsafe(method(returnKeyType))]
        fn return_key_type(&self) -> UIReturnKeyType {
            match self.ivars().configuration.borrow().input_action {
                TextInputAction::Unspecified | TextInputAction::Enter | TextInputAction::Previous => UIReturnKeyType::Default,
                TextInputAction::Done => UIReturnKeyType::Done,
                TextInputAction::Go => UIReturnKeyType::Go,
                TextInputAction::Next => UIReturnKeyType::Next,
                TextInputAction::Search => UIReturnKeyType::Search,
                TextInputAction::Send => UIReturnKeyType::Send,
            }
        }
    }

    unsafe impl UITextInput for TextInputView {
        #[unsafe(method_id(textInRange:))]
        // Markie patch: UIKit's text interaction can pass nil.
        fn text_in_range(&self, range: Option<&UITextRange>) -> Option<Retained<NSString>> {
            (|| {
            let range = self.validated_range(range?)?;
            self.with_handler(|handler| read_text(handler, range)).flatten()
            })()
        }
        #[unsafe(method(replaceRange:withText:))]
        fn replace_range(&self, range: Option<&UITextRange>, text: &NSString) {
            super::trace::trace!("replaceRange {:?}", text.to_string());
            if let Some(range) = self.validated_range_opt(range) {
                self.edit(|handler| {
                    if allowed_range(handler, &range) {
                        handler.replace_text_in_range(Some(range), &text.to_string());
                    }
                });
            }
        }
        #[unsafe(method_id(selectedTextRange))]
        fn selected_text_range(&self) -> Option<Retained<UITextRange>> {
            self.with_handler(|handler| {
                let selection = handler.selected_text_range(false)?;
                allowed_range(handler, &selection.range).then_some(selection)
            }).flatten().map(|selection| self.new_range(selection.range))
        }
        #[unsafe(method(setSelectedTextRange:))]
        fn set_selected_text_range(&self, range: Option<&UITextRange>) {
            if let Some(range) = self.validated_range_opt(range) {
                self.edit(|handler| {
                    if allowed_range(handler, &range) { handler.set_selected_text_range(range); }
                });
            }
        }
        #[unsafe(method_id(markedTextRange))]
        fn marked_text_range(&self) -> Option<Retained<UITextRange>> {
            self.with_handler(|handler| {
                let range = handler.marked_text_range()?;
                allowed_range(handler, &range).then_some(range)
            }).flatten().map(|range| self.new_range(range))
        }
        #[unsafe(method_id(markedTextStyle))]
        fn marked_text_style(&self) -> Option<Retained<NSDictionary<NSAttributedStringKey, AnyObject>>> {
            self.ivars().marked_style.borrow().clone()
        }
        #[unsafe(method(setMarkedTextStyle:))]
        unsafe fn set_marked_text_style(&self, style: Option<&NSDictionary<NSAttributedStringKey, AnyObject>>) {
            *self.ivars().marked_style.borrow_mut() = style.map(|style| style.copy());
        }
        #[unsafe(method(setMarkedText:selectedRange:))]
        fn set_marked_text(&self, text: Option<&NSString>, selection: NSRange) {
            self.ivars().window.with_window(IosWindowState::release_lifted_tap);
            let text = text.map(|text| text.to_string()).unwrap_or_default();
            let selection = checked_range(selection.location, selection.length, text.encode_utf16().count());
            self.edit(|handler| handler.replace_and_mark_text_in_range(None, &text, selection));
        }
        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) { self.edit(PlatformInputHandler::unmark_text); }
        #[unsafe(method_id(beginningOfDocument))]
        fn beginning_of_document(&self) -> Retained<UITextPosition> {
            self.new_position(self.document_range().map_or(0, |range| range.start))
        }
        #[unsafe(method_id(endOfDocument))]
        fn end_of_document(&self) -> Retained<UITextPosition> {
            self.new_position(self.document_range().map_or(0, |range| range.end))
        }
        #[unsafe(method_id(textRangeFromPosition:toPosition:))]
        fn text_range(&self, start: Option<&UITextPosition>, end: Option<&UITextPosition>) -> Option<Retained<UITextRange>> {
            (|| {
            let start = self.validated_offset_opt(start)?;
            let end = self.validated_offset_opt(end)?;
            Some(self.new_range(start.min(end)..start.max(end)))
            })()
        }
        #[unsafe(method_id(positionFromPosition:offset:))]
        fn position_offset(&self, position: Option<&UITextPosition>, offset: isize) -> Option<Retained<UITextPosition>> {
            (|| {
            let position = self.validated_offset_opt(position)?;
            let range = self.document_range()?;
            let offset = checked_offset(position, offset, range.end)?;
            (offset >= range.start).then(|| self.new_position(offset))
            })()
        }
        #[unsafe(method_id(positionFromPosition:inDirection:offset:))]
        fn position_direction(&self, position: Option<&UITextPosition>, direction: UITextLayoutDirection, offset: isize) -> Option<Retained<UITextPosition>> {
            (|| {
            let position = position?;
            self.validated_offset(position)?;
            if direction == UITextLayoutDirection::Left {
                return self.positionFromPosition_offset(position, offset.checked_neg()?);
            }
            if direction == UITextLayoutDirection::Right {
                return self.positionFromPosition_offset(position, offset);
            }
            let rectangle = self.caretRectForPosition(position);
            let sign = if direction == UITextLayoutDirection::Up { -1.0 } else { 1.0 };
            self.closestPositionToPoint(CGPoint::new(rectangle.origin.x, rectangle.origin.y + rectangle.size.height * (0.5 + sign * offset as f64)))
            })()
        }
        #[unsafe(method(comparePosition:toPosition:))]
        fn compare_position(&self, position: Option<&UITextPosition>, other: Option<&UITextPosition>) -> NSComparisonResult {
            let (Some(position), Some(other)) = (self.validated_offset_opt(position), self.validated_offset_opt(other)) else {
                return NSComparisonResult::Same;
            };
            match position.cmp(&other) {
                std::cmp::Ordering::Less => NSComparisonResult::Ascending,
                std::cmp::Ordering::Equal => NSComparisonResult::Same,
                std::cmp::Ordering::Greater => NSComparisonResult::Descending,
            }
        }
        #[unsafe(method(offsetFromPosition:toPosition:))]
        fn offset_from_position(&self, start: Option<&UITextPosition>, end: Option<&UITextPosition>) -> isize {
            let (Some(start), Some(end)) = (
                self.validated_offset_opt(start).and_then(|offset| isize::try_from(offset).ok()),
                self.validated_offset_opt(end).and_then(|offset| isize::try_from(offset).ok()),
            ) else { return 0; };
            end.saturating_sub(start)
        }
        #[unsafe(method_id(inputDelegate))]
        fn input_delegate(&self) -> Option<Retained<ProtocolObject<dyn UITextInputDelegate>>> { self.ivars().delegate.borrow().load() }
        #[unsafe(method(setInputDelegate:))]
        fn set_input_delegate(&self, delegate: Option<&ProtocolObject<dyn UITextInputDelegate>>) {
            *self.ivars().delegate.borrow_mut() = delegate.map(Weak::new).unwrap_or_default();
        }
        #[unsafe(method_id(tokenizer))]
        fn input_tokenizer(&self) -> Retained<ProtocolObject<dyn UITextInputTokenizer>> {
            let tokenizer = unsafe { UITextInputStringTokenizer::initWithTextInput(UITextInputStringTokenizer::alloc(self.mtm()), self) };
            ProtocolObject::from_retained(tokenizer)
        }
        #[unsafe(method_id(positionWithinRange:farthestInDirection:))]
        fn farthest_position(&self, range: Option<&UITextRange>, direction: UITextLayoutDirection) -> Option<Retained<UITextPosition>> {
            (|| {
            let range = self.validated_range_opt(range)?;
            let offset = if direction == UITextLayoutDirection::Left || direction == UITextLayoutDirection::Up { range.start } else { range.end };
            Some(self.new_position(offset))
            })()
        }
        #[unsafe(method_id(characterRangeByExtendingPosition:inDirection:))]
        fn extending_range(&self, position: Option<&UITextPosition>, direction: UITextLayoutDirection) -> Option<Retained<UITextRange>> {
            (|| {
            let offset = self.validated_offset_opt(position)?;
            let backwards = direction == UITextLayoutDirection::Left || direction == UITextLayoutDirection::Up;
            self.character_range(if backwards { offset.checked_sub(1)? } else { offset })
            })()
        }
        #[unsafe(method(baseWritingDirectionForPosition:inDirection:))]
        fn base_writing_direction(&self, position: Option<&UITextPosition>, _direction: UITextStorageDirection) -> NSWritingDirection {
            if self.validated_offset_opt(position).is_none() { return NSWritingDirection::Natural; }
            NSWritingDirection::Natural
        }
        #[unsafe(method(setBaseWritingDirection:forRange:))]
        fn set_base_writing_direction(&self, direction: NSWritingDirection, range: Option<&UITextRange>) {
            if self.validated_range_opt(range).is_none() { return; }
            if direction != NSWritingDirection::Natural {
                log::warn!("GPUI input handlers do not support overriding paragraph writing direction");
            }
        }
        #[unsafe(method(firstRectForRange:))]
        fn first_rect(&self, range: Option<&UITextRange>) -> CGRect {
            self.validated_range_opt(range).and_then(|range| self.bounds(range)).unwrap_or(CGRect::ZERO)
        }
        #[unsafe(method(caretRectForPosition:))]
        fn caret_rect(&self, position: Option<&UITextPosition>) -> CGRect {
            self.validated_offset_opt(position)
                .and_then(|offset| self.bounds(offset..offset))
                .map(nonempty_caret_rect)
                .unwrap_or(CGRect::ZERO)
        }
        #[unsafe(method_id(selectionRectsForRange:))]
        fn selection_rects(&self, range: Option<&UITextRange>) -> Retained<NSArray<UITextSelectionRect>> {
            (|| {
            let Some(range) = self.validated_range_opt(range) else { return NSArray::new(); };
            let bounds = self.with_handler(|handler| {
                if !allowed_range(handler, &range) { return Vec::new(); }
                handler.selection_bounds_for_range(range)
            }).unwrap_or_default();
            let count = bounds.len();
            let rectangles = bounds.into_iter().enumerate().map(|(index, bounds)| {
                    let this = SelectionRect::alloc(self.mtm()).set_ivars(SelectionRectIvars {
                        rect: native_rect(bounds),
                        contains_start: index == 0,
                        contains_end: index + 1 == count,
                    });
                    let this: Retained<SelectionRect> = unsafe { msg_send![super(this), init] };
                    this.into_super()
            }).collect::<Vec<_>>();
            NSArray::from_retained_slice(&rectangles)
            })()
        }
        #[unsafe(method_id(closestPositionToPoint:))]
        fn closest_position(&self, point: CGPoint) -> Option<Retained<UITextPosition>> {
            self.with_handler(|handler| {
                let offset = handler.character_index_for_point(gpui::point(px(point.x as f32), px(point.y as f32)))?;
                allowed_range(handler, &(offset..offset)).then_some(offset)
            }).flatten()
                .map(|offset| self.new_position(offset))
        }
        #[unsafe(method_id(closestPositionToPoint:withinRange:))]
        fn closest_position_within_range(&self, point: CGPoint, range: Option<&UITextRange>) -> Option<Retained<UITextPosition>> {
            (|| {
            let range = self.validated_range_opt(range)?;
            let position = self.closestPositionToPoint(point)?;
            Some(self.new_position(self.validated_offset(&position)?.clamp(range.start, range.end)))
            })()
        }
        #[unsafe(method_id(characterRangeAtPoint:))]
        fn character_range_at_point(&self, point: CGPoint) -> Option<Retained<UITextRange>> {
            (|| {
                let position = self.closestPositionToPoint(point)?;
                self.character_range(self.validated_offset(&position)?)
            })()
        }
        // Markie patch (lane G): the menu UIKit's text interaction shows
        // after a handle drag or a tap on the selection, in the order iOS
        // text views use (text_selection.rs).
        #[unsafe(method_id(editMenuForTextRange:suggestedActions:))]
        fn edit_menu_for_text_range(&self, _range: &UITextRange, suggested: &NSArray<UIMenuElement>) -> Option<Retained<UIMenu>> {
            Some(super::text_selection::ordered_edit_menu(suggested, self.mtm()))
        }
        #[unsafe(method_id(textInputView))]
        fn text_input_view(&self) -> Retained<UIView> {
            // GPUI's bounds and hit testing use the rendering view's coordinate space,
            // not the hidden responder's one-point frame.
            self.superview().unwrap_or_else(|| self.retain().into_super())
        }
    }

);

impl TextInputView {
    pub(super) fn new(frame: CGRect, main_thread: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main_thread).set_ivars(TextInputIvars {
            window: WindowReference::default(),
            input_field: Cell::new(None),
            session: RefCell::new(Rc::new(())),
            configuration: RefCell::new(TextInputConfiguration::default()),
            delegate: RefCell::new(Weak::default()),
            marked_style: RefCell::new(None),
            keyboard_desired: Cell::new(false),
            keyboard_eligible: Cell::new(false),
            reconciling_responder: Cell::new(false),
            update_pending: Cell::new(false),
            configuration_changed: Cell::new(false),
            selection_changed: Cell::new(false),
            content_changed: Cell::new(false),
            native_edit: Cell::new(false),
            known_state: RefCell::new(None),
            sync_pending: Cell::new(false),
            absorb_sync: Cell::new(false),
            keyboard_hold: Cell::new(KeyboardHold::Off),
            keyboard_holds: Cell::new(0),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    pub(super) fn set_window(&self, window: std::rc::Weak<IosWindowState>) {
        *self.ivars().window.0.borrow_mut() = window;
    }

    // Markie patch: UIKit's text interaction can pass nil.
    fn validated_offset_opt(&self, position: Option<&UITextPosition>) -> Option<usize> {
        self.validated_offset(position?)
    }

    fn validated_range_opt(&self, range: Option<&UITextRange>) -> Option<Range<usize>> {
        self.validated_range(range?)
    }

    fn validated_offset(&self, position: &UITextPosition) -> Option<usize> {
        let position = position.downcast_ref::<TextPosition>()?;
        Rc::ptr_eq(&position.ivars().session, &self.ivars().session.borrow())
            .then_some(position.ivars().offset)
    }

    fn validated_range(&self, range: &UITextRange) -> Option<Range<usize>> {
        let range = range.downcast_ref::<TextRange>()?;
        Rc::ptr_eq(&range.ivars().session, &self.ivars().session.borrow())
            .then(|| range.ivars().range.clone())
    }

    fn new_position(&self, offset: usize) -> Retained<UITextPosition> {
        TextPosition::new(offset, self.ivars().session.borrow().clone(), self.mtm())
    }

    fn new_range(&self, range: Range<usize>) -> Retained<UITextRange> {
        TextRange::new(range, self.ivars().session.borrow().clone(), self.mtm())
    }

    fn invalidate_session(&self) {
        // Retaining the token in native objects prevents identity reuse, even
        // after returning to a field or destroying and recreating a responder.
        *self.ivars().session.borrow_mut() = Rc::new(());
    }

    /// The key an on-screen keyboard edit stands for, if GPUI should get
    /// it as that key: not while an input method composes, and not for a
    /// hardware press GPUI has already seen and passed on.
    fn typed_key(&self, key: Option<&'static str>) -> Option<&'static str> {
        let key = key?;
        if self.composing() {
            return None;
        }
        let held = self.ivars().window.with_window(|window| window.system_holds_key(key)).unwrap_or(false);
        (!held).then_some(key)
    }

    /// Markie patch (lane H): the on-screen keyboard selects the character
    /// it is about to delete before it sends `deleteBackward`. Backspace on
    /// that selection would delete it as a selection, skipping the editors'
    /// rules for Backspace at a caret (list markup), so a selection of one
    /// character becomes a caret after it. Backspace there deletes the same
    /// character when no rule applies, as it would for a user's selection.
    fn collapse_keyboard_selection(&self) {
        self.with_handler(|handler| {
            let Some(selection) = handler.selected_text_range(false) else { return };
            let range = selection.range;
            if range.is_empty() || range.len() > COMPOSED_WINDOW {
                return;
            }
            let Some(text) = read_text(handler, range.clone()) else { return };
            if composed_character_range(&text, 0).is_some_and(|character| character.end == text.length()) {
                super::trace::trace!("keyboard selection {range:?} becomes a caret");
                handler.set_selected_text_range(range.end..range.end);
            }
        });
    }

    /// Whether an input method is composing marked text.
    fn composing(&self) -> bool {
        self.with_handler(|handler| handler.marked_text_range()).flatten().is_some()
    }

    fn with_handler<R>(&self, callback: impl FnOnce(&mut PlatformInputHandler) -> R) -> Option<R> {
        self.ivars()
            .window
            .with_window(|window| window.with_input_handler(callback))
            .flatten()
    }

    fn edit(&self, callback: impl FnOnce(&mut PlatformInputHandler)) {
        let previous = self.ivars().native_edit.replace(true);
        self.with_handler(|handler| {
            let selected = handler.selected_text_range(false);
            let marked = handler.marked_text_range();
            let selection_allowed =
                selected.is_some_and(|selection| allowed_range(handler, &selection.range));
            let marked_allowed = marked.is_none_or(|range| allowed_range(handler, &range));
            if handler.query_accepts_focused_text_input() && selection_allowed && marked_allowed {
                callback(handler);
            }
        });
        self.ivars().native_edit.set(previous);
        // Markie patch (lane G): UIKit made this change; the next frame's
        // check records it without telling UIKit again.
        self.ivars().absorb_sync.set(true);
        // Typing hides the edit menu, as in any iOS text view.
        for interaction in self.interactions() {
            let interaction: &AnyObject = interaction.as_ref();
            if let Some(menu) = interaction.downcast_ref::<UIEditMenuInteraction>() {
                menu.dismissMenu();
            }
        }
    }

    fn document_range(&self) -> Option<Range<usize>> {
        self.with_handler(document_range).flatten()
    }

    fn bounds(&self, range: Range<usize>) -> Option<CGRect> {
        self.with_handler(|handler| {
            if !allowed_range(handler, &range) {
                return None;
            }
            handler.bounds_for_range(range)
        })
        .flatten()
        .map(native_rect)
    }

    fn character_range(&self, offset: usize) -> Option<Retained<UITextRange>> {
        // Markie patch (lane G): read the characters around the offset, not
        // the whole document; editors now expose all of it.
        let near = self.with_handler(|handler| {
            let document = document_range(handler)?;
            let start = offset.saturating_sub(COMPOSED_WINDOW).max(document.start);
            let end = offset.saturating_add(COMPOSED_WINDOW).min(document.end);
            Some((start, read_text(handler, start..end)?))
        }).flatten();
        let (base, text) = match near {
            Some(near) => near,
            None => {
                let (document_range, text) = self.document_text()?;
                (document_range.start, text)
            }
        };
        let character = composed_character_range(&text, offset.checked_sub(base)?)?;
        Some(self.new_range((base + character.start)..(base + character.end)))
    }

    /// Markie patch (lane G): the focused text as UIKit should see it now.
    fn snapshot(&self) -> Option<KnownState> {
        self.with_handler(|handler| {
            if !handler.query_accepts_focused_text_input() {
                return None;
            }
            let document = document_range(handler)?;
            let selection = handler.selected_text_range(false)?.range;
            let geometry = (!selection.is_empty())
                .then(|| handler.bounds_for_range(selection.clone()))
                .flatten()
                .map(|bounds| {
                    let round = |value: gpui::Pixels| f32::from(value).round() as i32;
                    (round(bounds.origin.x), round(bounds.origin.y), round(bounds.size.width), round(bounds.size.height))
                });
            Some(KnownState { selection, length: document.len(), geometry })
        })
        .flatten()
    }

    /// Markie patch (lane G): compares the focused text with what UIKit
    /// knows, after the frame that is being drawn (`syncTextState`).
    pub(super) fn schedule_sync(&self) {
        if self.ivars().sync_pending.replace(true) {
            return;
        }
        unsafe {
            self.performSelector_withObject_afterDelay(sel!(syncTextState), None, 0.0);
        }
    }

    /// Markie patch (lane G): sets the selection for a gesture UIKit does
    /// not drive itself (the selection autoscroll), and tells UIKit.
    pub(super) fn select_natively(&self, range: Range<usize>) {
        self.edit(|handler| {
            if allowed_range(handler, &range) {
                handler.set_selected_text_range(range);
            }
        });
        self.ivars().selection_changed.set(true);
        self.refresh_keyboard();
    }

    /// Markie patch (lane G): the selection's range and the carets at its
    /// two ends, in the Metal view's coordinates.
    pub(super) fn selection_ends(&self) -> Option<(Range<usize>, gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>)> {
        self.with_handler(|handler| {
            let range = handler.selected_text_range(false)?.range;
            let start = handler.bounds_for_range(range.start..range.start)?;
            let end = handler.bounds_for_range(range.end..range.end)?;
            Some((range, start, end))
        })
        .flatten()
    }

    /// Markie patch (lane G): the text offset under a point, if any.
    pub(super) fn offset_at(&self, point: gpui::Point<gpui::Pixels>) -> Option<usize> {
        self.with_handler(|handler| {
            let offset = handler.character_index_for_point(point)?;
            allowed_range(handler, &(offset..offset)).then_some(offset)
        })
        .flatten()
    }

    /// Markie patch (lane G): the focused input's element, in the Metal
    /// view's coordinates.
    pub(super) fn element_bounds(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.with_handler(|handler| {
            handler.query_accepts_focused_text_input().then(|| handler.element_bounds()).flatten()
        })
        .flatten()
    }

    fn document_text(&self) -> Option<(Range<usize>, Retained<NSString>)> {
        self.with_handler(|handler| {
            let range = document_range(handler)?;
            let text = read_text(handler, range.clone())?;
            Some((range, text))
        })
        .flatten()
    }

    /// Markie patch: reconciles the responder now, for a text gesture that
    /// needs it before UIKit shows a selection.
    pub(super) fn reconcile_now(&self) {
        unsafe { msg_send![self, reconcileTextInput] }
    }

    /// Markie patch: selects the word around an empty selection, the way a
    /// long press does in iOS text. Returns whether it selected one.
    pub(super) fn select_word_at_caret(&self) -> bool {
        let Some(selected) = self.selectedTextRange() else { return false; };
        if selected.isEmpty() { } else { return false; }
        let caret = selected.start();
        let tokenizer = self.tokenizer();
        let word = [UITextStorageDirection::Forward, UITextStorageDirection::Backward]
            .into_iter()
            .find_map(|direction| tokenizer.rangeEnclosingPosition_withGranularity_inDirection(&caret, UITextGranularity::Word, direction.0));
        let Some(range) = word.and_then(|word| self.validated_range(&word)) else { return false; };
        if range.is_empty() { return false; }
        self.with_handler(|handler| {
            if allowed_range(handler, &range) { handler.set_selected_text_range(range); }
        });
        self.ivars().selection_changed.set(true);
        self.refresh_keyboard();
        true
    }

    /// Markie patch: tells UIKit an edit command changed the text and selection.
    pub(super) fn note_edit(&self) {
        self.ivars().content_changed.set(true);
        self.ivars().selection_changed.set(true);
        self.refresh_keyboard();
    }

    /// Markie patch: the first line of the selection, in the Metal view's
    /// coordinates, for placing the edit menu.
    pub(super) fn selection_first_rect(&self) -> Option<CGRect> {
        let range = self.with_handler(|handler| handler.selected_text_range(false)).flatten()?.range;
        self.bounds(range)
    }

    pub(super) fn can_perform(&self, command: EditCommand) -> bool {
        self.with_handler(|handler| {
            let Some(document) = document_range(handler) else { return false; };
            let Some(selection) = handler.selected_text_range(false) else { return false; };
            let editable = handler.query_accepts_focused_text_input();
            match command {
                EditCommand::Copy => !selection.range.is_empty(),
                EditCommand::Cut => editable && !selection.range.is_empty(),
                // Markie patch (lane B): images and file URLs paste too
                // (clipboard.rs). Asking does not trigger the paste prompt.
                EditCommand::Paste => editable && unsafe {
                    let pasteboard = UIPasteboard::generalPasteboard();
                    pasteboard.hasStrings() || pasteboard.hasImages() || pasteboard.hasURLs()
                },
                EditCommand::SelectAll => !document.is_empty() && selection.range != document,
            }
        }).unwrap_or(false)
    }

    fn perform(&self, command: EditCommand) {
        self.ivars().window.with_window(|window| window.perform_edit_command(command));
    }

    pub(super) fn set_keyboard_visible(&self, visible: bool) {
        self.ivars().keyboard_desired.set(visible);
        self.refresh_keyboard();
    }

    pub(super) fn set_input_field(&self, field: Option<gpui::FocusId>) {
        // Markie patch (lane K): a held keyboard stays down for its field.
        let (hold, held) = self.ivars().keyboard_hold.get().on_field(field);
        self.ivars().keyboard_hold.set(hold);
        // Taking the handler during draw must not clear this identity: the
        // replacement adapter can still represent the same focused document.
        if self.ivars().input_field.replace(field) != field {
            self.invalidate_session();
            self.ivars().known_state.replace(None);
            if field.is_some() {
                self.ivars().content_changed.set(true);
                self.ivars().selection_changed.set(true);
                if !held {
                    self.set_keyboard_visible(true);
                }
            }
        }
    }

    /// Markie patch (lane K): puts the keyboard down and keeps it down for
    /// the next field to take the text input, until a tap in that text, a
    /// long press or another field (`KeyboardHold`). The field keeps GPUI's
    /// focus, so its shortcuts and its selection gestures still work.
    pub(super) fn hold_keyboard(&self) {
        self.ivars().keyboard_holds.set(self.ivars().keyboard_holds.get().wrapping_add(1));
        self.ivars().keyboard_hold.set(KeyboardHold::Next);
        self.set_keyboard_visible(false);
    }

    /// Markie patch (lane K): how many holds have started. A tap compares it
    /// before and after GPUI handles it (`release_hold_after_tap`).
    pub(super) fn keyboard_hold_count(&self) -> u64 {
        self.ivars().keyboard_holds.get()
    }

    /// Markie patch (lane K): whether the keyboard is held down for the
    /// field that has the text input now.
    pub(super) fn keyboard_held_for_field(&self) -> bool {
        matches!(self.ivars().keyboard_hold.get(), KeyboardHold::Field(_))
    }

    /// Markie patch (lane K): whether the keyboard was just asked up for the
    /// field that has the text input, and this view takes the keys only once
    /// the queued `reconcileTextInput` runs. A key pressed until then reaches
    /// the Metal view.
    pub(super) fn keyboard_coming_for_field(&self) -> bool {
        let ivars = self.ivars();
        ivars.input_field.get().is_some()
            && !ivars.keyboard_hold.get().holds()
            && ivars.keyboard_desired.get()
            && ivars.update_pending.get()
            && !self.isFirstResponder()
    }

    /// Markie patch (lane K): ends a hold; the caller shows the keyboard.
    pub(super) fn end_keyboard_hold(&self) {
        self.ivars().keyboard_hold.set(KeyboardHold::Off);
    }

    /// Markie patch (lane K): a tap GPUI handled, in the focused text or
    /// not. Returns whether it lets a held keyboard up.
    pub(super) fn keyboard_hold_tapped(&self, in_focused_text: bool) -> bool {
        let (hold, release) = self.ivars().keyboard_hold.get().on_tap(in_focused_text);
        self.ivars().keyboard_hold.set(hold);
        release
    }

    pub(super) fn refresh_keyboard(&self) {
        if self.ivars().update_pending.replace(true) {
            return;
        }
        // Draw temporarily takes the handler and owns the GPUI Window borrow.
        // A single deferred reconciliation observes its final state, never a
        // stale queued request to become first responder after focus was lost.
        unsafe {
            self.performSelector_withObject_afterDelay(sel!(reconcileTextInput), None, 0.0);
        }
    }

    pub(super) fn set_configuration(&self, configuration: &TextInputConfiguration) {
        if *self.ivars().configuration.borrow() == *configuration {
            return;
        }
        *self.ivars().configuration.borrow_mut() = configuration.clone();
        self.ivars().configuration_changed.set(true);
        self.refresh_keyboard();
    }

    pub(super) fn state_changed(&self, change: TextInputStateChange) {
        match change {
            TextInputStateChange::FocusGained => {
                self.ivars().content_changed.set(true);
                self.ivars().selection_changed.set(true);
                // Markie patch (lane K): not while held; `set_input_field`
                // ends a hold kept for another field.
                if !self.ivars().keyboard_hold.get().holds() {
                    self.set_keyboard_visible(true);
                }
            }
            TextInputStateChange::FocusLost => {
                self.invalidate_session();
                self.ivars().known_state.replace(None);
                self.ivars().input_field.set(None);
                self.set_keyboard_visible(false);
            }
            TextInputStateChange::SelectionChanged | TextInputStateChange::ContentChanged => {
                if self.ivars().native_edit.get() {
                    return;
                }
                self.ivars().selection_changed.set(true);
                if matches!(change, TextInputStateChange::ContentChanged) {
                    self.ivars().content_changed.set(true);
                }
                self.refresh_keyboard();
            }
        }
    }
}

pub(super) fn edit_command(action: Sel) -> Option<EditCommand> {
    if action == sel!(cut:) {
        Some(EditCommand::Cut)
    } else if action == sel!(copy:) {
        Some(EditCommand::Copy)
    } else if action == sel!(paste:) {
        Some(EditCommand::Paste)
    } else if action == sel!(selectAll:) {
        Some(EditCommand::SelectAll)
    } else {
        None
    }
}

/// Markie patch (lane G): how many UTF-16 units around an offset are read to
/// find the composed character there. The longest emoji sequences are
/// under 32 units.
const COMPOSED_WINDOW: usize = 32;

fn native_rect(bounds: gpui::Bounds<gpui::Pixels>) -> CGRect {
    CGRect::new(
        CGPoint::new(f64::from(bounds.origin.x), f64::from(bounds.origin.y)),
        CGSize::new(f64::from(bounds.size.width), f64::from(bounds.size.height)),
    )
}

fn nonempty_caret_rect(mut rect: CGRect) -> CGRect {
    // GPUI can report a zero-width insertion location; UIKit needs a visible caret.
    rect.size.width = rect.size.width.max(1.);
    rect
}

fn contains_range(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.start <= inner.end && inner.end <= outer.end
}

pub(super) fn document_range(handler: &mut PlatformInputHandler) -> Option<Range<usize>> {
    handler
        .text_input_editable_range()
        .or_else(|| handler.text_length_utf16().map(|length| 0..length))
        .filter(|range| range.start <= range.end)
}

fn allowed_range(handler: &mut PlatformInputHandler, range: &Range<usize>) -> bool {
    document_range(handler).is_some_and(|editable| contains_range(&editable, range))
}

fn read_text(
    handler: &mut PlatformInputHandler,
    range: Range<usize>,
) -> Option<Retained<NSString>> {
    if !allowed_range(handler, &range) {
        return None;
    }
    let mut adjusted = None;
    let text = handler.text_for_range(range.clone(), &mut adjusted)?;
    // UIKit cannot represent an adjusted range alongside the returned string.
    // Do not shift the origin or expose text across an editable-region boundary.
    if adjusted.is_some_and(|adjusted| adjusted != range)
        || text.encode_utf16().count() != range.len()
    {
        return None;
    }
    Some(NSString::from_str(&text))
}

fn checked_range(location: usize, length: usize, document_length: usize) -> Option<Range<usize>> {
    let end = location.checked_add(length)?;
    (end <= document_length).then_some(location..end)
}

fn composed_character_range(text: &NSString, offset: usize) -> Option<Range<usize>> {
    // NSString uses UTF-16 and keeps surrogate pairs, combining marks, and
    // emoji sequences together. Check first: its API raises on an invalid index.
    if offset >= text.length() {
        return None;
    }
    let range = text.rangeOfComposedCharacterSequenceAtIndex(offset);
    checked_range(range.location, range.length, text.length())
}

fn checked_offset(position: usize, offset: isize, document_length: usize) -> Option<usize> {
    let position = position.checked_add_signed(offset)?;
    (position <= document_length).then_some(position)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn insertion_geometry_has_a_visible_caret_width() {
        let rect = nonempty_caret_rect(CGRect::new(CGPoint::new(12., 20.), CGSize::new(0., 30.)));
        assert_eq!(rect.origin, CGPoint::new(12., 20.));
        assert_eq!(rect.size, CGSize::new(1., 30.));
    }

    define_class!(
        #[unsafe(super = UIView)]
        #[thread_kind = MainThreadOnly]
        #[name = "GPUICompetingResponderTestView"]
        struct CompetingResponder;

        unsafe impl NSObjectProtocol for CompetingResponder {}

        impl CompetingResponder {
            #[unsafe(method(canBecomeFirstResponder))]
            fn can_become_first_responder(&self) -> bool { true }
        }
    );

    define_class!(
        #[unsafe(super = objc2_foundation::NSObject)]
        #[thread_kind = MainThreadOnly]
        #[name = "GPUITextInputTestDelegate"]
        #[ivars = RefCell<Vec<&'static str>>]
        struct InputDelegate;

        unsafe impl NSObjectProtocol for InputDelegate {}
        unsafe impl UITextInputDelegate for InputDelegate {
            #[unsafe(method(selectionWillChange:))]
            fn selection_will_change(&self, _input: Option<&ProtocolObject<dyn UITextInput>>) {
                self.ivars().borrow_mut().push("selection-will");
            }
            #[unsafe(method(selectionDidChange:))]
            fn selection_did_change(&self, _input: Option<&ProtocolObject<dyn UITextInput>>) {
                self.ivars().borrow_mut().push("selection-did");
            }
            #[unsafe(method(textWillChange:))]
            fn text_will_change(&self, _input: Option<&ProtocolObject<dyn UITextInput>>) {
                self.ivars().borrow_mut().push("text-will");
            }
            #[unsafe(method(textDidChange:))]
            fn text_did_change(&self, _input: Option<&ProtocolObject<dyn UITextInput>>) {
                self.ivars().borrow_mut().push("text-did");
            }
            #[unsafe(method(conversationContext:didChange:))]
            fn conversation_context_did_change(
                &self,
                _context: Option<&UIConversationContext>,
                _input: Option<&ProtocolObject<dyn UITextInput>>,
            ) {
                self.ivars().borrow_mut().push("conversation-did");
            }
        }
    );

    #[allow(
        dead_code,
        reason = "called by the main-thread integration-test harness"
    )]
    pub(crate) fn native_protocol_smoke_test(main_thread: MainThreadMarker) {
        stale_native_objects_test(main_thread);
        let view = TextInputView::new(CGRect::ZERO, main_thread);
        let position = view.new_position(3);
        assert_eq!(view.validated_offset(&position), Some(3));
        let range = view.new_range(1..3);
        assert_eq!(view.validated_offset(&range.start()), Some(1));
        assert_eq!(view.validated_offset(&range.end()), Some(3));
        assert!(!range.isEmpty());
        assert!(view.new_range(3..3).isEmpty());

        let text = NSString::from_str("a😀e\u{301}👨‍👩‍👧‍👦");
        assert_eq!(composed_character_range(&text, 1), Some(1..3));
        assert_eq!(composed_character_range(&text, 2), Some(1..3));
        assert_eq!(composed_character_range(&text, 4), Some(3..5));
        assert_eq!(composed_character_range(&text, 6), Some(5..16));
        assert_eq!(composed_character_range(&text, 16), None);

        view.set_window(std::rc::Weak::new());
        assert!(!view.canBecomeFirstResponder());
        view.set_keyboard_visible(true);
        view.reconcile_text_input(sel!(reconcileTextInput));
        assert!(!view.canBecomeFirstResponder());
        assert!(!view.hasText());
        assert!(view.selectedTextRange().is_none());
        assert!(view.markedTextRange().is_none());
        assert_eq!(view.validated_offset(&view.beginningOfDocument()), Some(0));
        assert_eq!(view.validated_offset(&view.endOfDocument()), Some(0));
        assert_eq!(
            view.offsetFromPosition_toPosition(&range.start(), &range.end()),
            2
        );
        assert_eq!(
            view.comparePosition_toPosition(&range.start(), &range.end()),
            NSComparisonResult::Ascending
        );
        assert!(
            view.textRangeFromPosition_toPosition(&range.end(), &range.start())
                .is_some()
        );
        view.tokenizer();
        let delegate = InputDelegate::alloc(main_thread).set_ivars(RefCell::default());
        let delegate: Retained<InputDelegate> = unsafe { msg_send![super(delegate), init] };
        view.setInputDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        view.state_changed(TextInputStateChange::ContentChanged);
        view.state_changed(TextInputStateChange::SelectionChanged);
        assert!(delegate.ivars().borrow().is_empty());
        objc2::rc::autoreleasepool(|_| {
            view.reconcile_text_input(sel!(reconcileTextInput));
        });
        assert_eq!(
            *delegate.ivars().borrow(),
            ["text-will", "selection-will", "selection-did", "text-did"]
        );

        // Delegate queries may leave autoreleased references on the native pool.
        objc2::rc::autoreleasepool(|_| {
            let mut fields = slotmap::SlotMap::<gpui::FocusId, ()>::with_key();
            let first_field = fields.insert(());
            let second_field = fields.insert(());
            delegate.ivars().borrow_mut().clear();
            view.set_input_field(Some(first_field));
            view.reconcile_text_input(sel!(reconcileTextInput));
            assert_eq!(
                *delegate.ivars().borrow(),
                ["text-will", "selection-will", "selection-did", "text-did"]
            );

            view.set_keyboard_visible(false);
            view.reconcile_text_input(sel!(reconcileTextInput));
            assert_eq!(view.ivars().input_field.get(), Some(first_field));
            delegate.ivars().borrow_mut().clear();
            view.set_input_field(Some(first_field));
            view.refresh_keyboard();
            view.reconcile_text_input(sel!(reconcileTextInput));
            assert!(!view.ivars().keyboard_desired.get());
            assert!(delegate.ivars().borrow().is_empty());

            view.set_keyboard_visible(true);
            assert_eq!(view.ivars().input_field.get(), Some(first_field));
            assert!(view.ivars().keyboard_desired.get());

            view.set_input_field(Some(second_field));
            assert!(view.ivars().keyboard_desired.get());
            view.reconcile_text_input(sel!(reconcileTextInput));
            assert_eq!(
                *delegate.ivars().borrow(),
                ["text-will", "selection-will", "selection-did", "text-did"]
            );
            view.state_changed(TextInputStateChange::FocusLost);
            assert_eq!(view.ivars().input_field.get(), None);
            assert!(!view.ivars().keyboard_desired.get());
        });

        drop(delegate);
        assert!(view.inputDelegate().is_none());
        view.setMarkedText_selectedRange(Some(&text), NSRange::new(1, 2));
        view.unmarkText();
        view.set_configuration(&TextInputConfiguration {
            autocorrect: true,
            autocapitalize: Autocapitalize::Sentences,
            suggestions: true,
            input_action: TextInputAction::Search,
        });
        assert_eq!(view.autocorrectionType(), UITextAutocorrectionType::Yes);
        assert_eq!(
            view.autocapitalizationType(),
            UITextAutocapitalizationType::Sentences
        );
        assert_eq!(view.spellCheckingType(), UITextSpellCheckingType::Yes);
        assert_eq!(view.returnKeyType(), UIReturnKeyType::Search);
        view.set_keyboard_visible(false);
        view.reconcile_text_input(sel!(reconcileTextInput));
        assert!(!view.canBecomeFirstResponder());

        #[allow(deprecated)] // The standalone protocol harness has no UIApplication scene.
        let window = UIWindow::initWithFrame(
            UIWindow::alloc(main_thread),
            CGRect::new(CGPoint::ZERO, CGSize::new(320., 480.)),
        );
        let controller = UIViewController::new(main_thread);
        controller.setView(Some(&view));
        window.setRootViewController(Some(&controller));
        window.makeKeyAndVisible();
        view.set_keyboard_visible(true);
        // This fixture has no GPUI handler; permit native responder activation
        // directly to isolate UIKit-driven resignation from document queries.
        view.ivars().keyboard_eligible.set(true);
        assert!(view.becomeFirstResponder());
        assert!(view.isFirstResponder());
        assert!(view.resignFirstResponder());
        assert!(!view.isFirstResponder());
        assert!(
            !view.ivars().keyboard_desired.get(),
            "native resignation must cancel the outstanding keyboard request"
        );

        view.refresh_keyboard();
        view.reconcile_text_input(sel!(reconcileTextInput));
        assert!(!view.ivars().keyboard_desired.get());
        assert!(!view.isFirstResponder());

        view.set_keyboard_visible(true);
        view.ivars().keyboard_eligible.set(true);
        assert!(view.becomeFirstResponder());
        let other = CompetingResponder::alloc(main_thread).set_ivars(());
        let other: Retained<CompetingResponder> =
            unsafe { msg_send![super(other), initWithFrame: CGRect::ZERO] };
        view.addSubview(&other);
        assert!(other.becomeFirstResponder());
        assert!(!view.isFirstResponder());
        assert!(!view.ivars().keyboard_desired.get());
        view.refresh_keyboard();
        view.reconcile_text_input(sel!(reconcileTextInput));
        assert!(other.isFirstResponder());

        view.set_keyboard_visible(true);
        view.ivars().keyboard_eligible.set(true);
        assert!(view.becomeFirstResponder());
        // A temporary lack of an eligible handler during reconciliation must
        // not discard a still-pending application request to show the keyboard.
        view.reconcile_text_input(sel!(reconcileTextInput));
        assert!(!view.isFirstResponder());
        assert!(view.ivars().keyboard_desired.get());
        // Resigning an already inactive view must not cancel a queued request.
        view.resignFirstResponder();
        assert!(view.ivars().keyboard_desired.get());
        window.setHidden(true);
    }

    fn stale_native_objects_test(main_thread: MainThreadMarker) {
        let view = TextInputView::new(CGRect::ZERO, main_thread);
        let mut fields = slotmap::SlotMap::<gpui::FocusId, ()>::with_key();
        let first = fields.insert(());
        let second = fields.insert(());
        view.set_input_field(Some(first));
        let old_start = view.beginningOfDocument();
        let old_range = view.new_range(1..3);
        assert_eq!(view.validated_range(&old_range), Some(1..3));
        assert!(contains_range(&(0..4), &(1..3)));

        // Both documents have the same UTF-16 extent: bounds checks alone
        // cannot distinguish the old A range from a valid B range.
        view.set_input_field(Some(second));
        assert_eq!(
            view.validated_range(&old_range),
            None,
            "A range must be rejected immediately on switching to equally-sized B"
        );
        assert!(
            view.textRangeFromPosition_toPosition(&old_start, &view.endOfDocument())
                .is_none(),
            "the native protocol must reject a stale position before reconciliation"
        );
        let fresh_start = view.beginningOfDocument();
        let fresh_range = view.new_range(1..3);
        assert_eq!(view.validated_offset(&fresh_start), Some(0));
        assert_eq!(view.validated_range(&fresh_range), Some(1..3));
        assert_eq!(view.validated_offset(&old_range.start()), None);
        assert_eq!(view.validated_offset(&old_range.end()), None);
        assert_eq!(
            view.comparePosition_toPosition(&old_range.start(), &fresh_start),
            NSComparisonResult::Same
        );
        assert_eq!(
            view.offsetFromPosition_toPosition(&old_range.start(), &fresh_start),
            0
        );
        assert!(
            view.positionWithinRange_farthestInDirection(&old_range, UITextLayoutDirection::Right)
                .is_none()
        );
        assert!(
            view.positionWithinRange_farthestInDirection(
                &fresh_range,
                UITextLayoutDirection::Right
            )
            .is_some()
        );
        assert!(
            view.positionFromPosition_inDirection_offset(
                &old_start,
                UITextLayoutDirection::Down,
                1
            )
            .is_none()
        );
        assert!(
            view.textRangeFromPosition_toPosition(&fresh_start, &view.endOfDocument())
                .is_some()
        );
        view.set_input_field(Some(first));
        assert_eq!(
            view.validated_range(&old_range),
            None,
            "A→B→A must not revive A objects"
        );
        assert_eq!(view.validated_offset(&old_start), None);
        let returned_start = view.beginningOfDocument();
        let returned_range = view.new_range(1..3);
        view.set_input_field(Some(first));
        view.state_changed(TextInputStateChange::ContentChanged);
        assert_eq!(view.validated_offset(&returned_start), Some(0));
        assert_eq!(view.validated_range(&returned_range), Some(1..3));
        view.state_changed(TextInputStateChange::FocusLost);
        assert_eq!(view.validated_offset(&returned_start), None);
        assert_eq!(view.validated_range(&returned_range), None);
        let foreign = TextInputView::new(CGRect::ZERO, main_thread);
        assert_eq!(foreign.validated_offset(&view.beginningOfDocument()), None);
        assert_eq!(foreign.validated_range(&view.new_range(1..3)), None);
        assert!(
            foreign
                .textRangeFromPosition_toPosition(
                    &view.beginningOfDocument(),
                    &foreign.endOfDocument()
                )
                .is_none()
        );
    }

    #[allow(
        dead_code,
        reason = "called by the main-thread integration-test harness"
    )]
    pub(crate) fn stale_objects_do_not_route_to_handler(
        main_thread: MainThreadMarker,
        handler_queries: impl Fn() -> usize,
    ) {
        let view = TextInputView::new(CGRect::ZERO, main_thread);
        let mut fields = slotmap::SlotMap::<gpui::FocusId, ()>::with_key();
        view.set_input_field(Some(fields.insert(())));
        let old_range = view.new_range(1..3);
        let old_position = old_range.start();
        view.set_input_field(Some(fields.insert(())));
        let queries_before = handler_queries();
        let replacement = NSString::from_str("x");
        view.replaceRange_withText(&old_range, &replacement);
        view.setSelectedTextRange(Some(&old_range));
        assert!(view.textInRange(&old_range).is_none());
        assert_eq!(view.firstRectForRange(&old_range), CGRect::ZERO);
        assert_eq!(view.caretRectForPosition(&old_position), CGRect::ZERO);
        assert!(view.selectionRectsForRange(&old_range).is_empty());
        assert!(view.positionFromPosition_offset(&old_position, 1).is_none());
        assert!(
            view.characterRangeByExtendingPosition_inDirection(
                &old_position,
                UITextLayoutDirection::Right
            )
            .is_none()
        );
        assert!(
            view.closestPositionToPoint_withinRange(CGPoint::ZERO, &old_range)
                .is_none()
        );
        assert_eq!(
            handler_queries(),
            queries_before,
            "stale mutations and reads must be rejected before resolving B's handler"
        );

        // The fixture has no GPUI document, but counts attempts to resolve one.
        // Fresh mutations must reach that boundary, so an absent-handler no-op
        // cannot make the stale-object assertion pass vacuously.
        let fresh_range = view.new_range(1..3);
        view.replaceRange_withText(&fresh_range, &replacement);
        assert_eq!(handler_queries(), queries_before + 1);
        view.setSelectedTextRange(Some(&fresh_range));
        assert_eq!(handler_queries(), queries_before + 2);
    }

    #[test]
    fn utf16_ranges_and_offsets() {
        assert!(contains_range(&(4..8), &(4..4)));
        assert!(contains_range(&(4..8), &(8..8)));
        assert!(!contains_range(&(4..8), &(3..5)));
        assert!(!contains_range(&(4..8), &(7..9)));
        let reversed_range = Range { start: 6, end: 5 };
        assert!(!contains_range(&(4..8), &reversed_range));
        let length = "a😀e\u{301}".encode_utf16().count();
        assert_eq!(length, 5);
        assert_eq!(checked_range(1, 2, length), Some(1..3));
        assert_eq!(checked_range(length, 0, length), Some(length..length));
        assert_eq!(checked_range(usize::MAX, 1, length), None);
        assert_eq!(checked_range(4, 2, length), None);
        assert_eq!(checked_offset(3, -2, length), Some(1));
        assert_eq!(checked_offset(0, -1, length), None);
        assert_eq!(checked_offset(length, 1, length), None);
        assert_eq!(checked_offset(0, isize::MIN, length), None);
    }
}
