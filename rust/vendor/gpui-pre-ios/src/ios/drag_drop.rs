//! Markie patch: UIKit drag and drop for GPUI windows.
//!
//! Drops: a `UIDropInteraction` on GPUI's view turns a drop session into
//! GPUI's file-drop events, as the Mac's `NSDraggingDestination` does:
//! `Entered` with paths, `Pending` while it moves, `Submit` on the drop and
//! `Exited` when it leaves or ends. UIKit lets a destination load the dropped
//! items only once the user lets go, so while the session hovers GPUI sees
//! placeholder paths with the items' names. On the drop each item is loaded:
//! opened in place when the source allows it (security-scoped access is
//! started and kept), otherwise copied into a temporary folder of ours. GPUI
//! then gets `Entered` with the real paths, `Submit` and `Exited`.
//!
//! Drags out: a `UIDragInteraction` on the same view. A lift over selected
//! text drags that text. Anywhere else the lift asks GPUI whether an element
//! there drags files: it replays the touch as a mouse press and a move out of
//! the window, which is what makes GPUI promote an internal drag to a
//! platform drag on the Mac (`start_external_drag`). If GPUI hands over a
//! payload, its files become the drag items; GPUI keeps the internal drag
//! aside, so dropping back on the window restores it (`restore_platform_drag`)
//! and in-app targets still get their own value.

use super::{IosWindowState, WindowReference, security_scope};
use crate::files_support::dropped_file_name;
use block2::RcBlock;
use futures::channel::oneshot;
use gpui::{
    ExternalDragPayload, ExternalPaths, FileDropEvent, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point, px,
};
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSError, NSItemProvider, NSItemProviderFileOptions, NSObject, NSObjectProtocol,
    NSString, NSURL,
};
use objc2_ui_kit::{
    UIColor, UIDragDropSession, UIDragInteraction, UIDragInteractionDelegate, UIDragItem,
    UIDragPreviewParameters, UIDragPreviewTarget, UIDragSession, UIDropInteraction,
    UIDropInteractionDelegate, UIDropOperation, UIDropProposal, UIDropSession, UILabel,
    UITargetedDragPreview, UIView,
};
use objc2_uniform_type_identifiers::{UTType, UTTypeText};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Where GPUI is asked to move the pointer so an internal drag leaves the window.
const OUTSIDE: Point<Pixels> = Point {
    x: px(-10_000.),
    y: px(-10_000.),
};

#[derive(Default)]
pub(super) struct DragDropState {
    window: WindowReference,
    /// The files of the drag this window started, while it runs.
    outgoing: RefCell<Option<Vec<PathBuf>>>,
    /// True while a lift asks GPUI for a drag payload.
    probing: Cell<bool>,
    /// The payload GPUI handed over during the probe.
    offered: RefCell<Option<ExternalDragPayload>>,
    /// Whether GPUI has seen `Entered` for the current drop session.
    entered: Cell<bool>,
    /// The drop of this window's own files was submitted; conclude it.
    submitted_local: Cell<bool>,
    /// Markie patch (lane F, ENG-9433): where the current file drag was
    /// lifted, so a lift released in place can open the context menu.
    lifted_at: Cell<Option<Point<Pixels>>>,
    /// Markie patch (lane F): the lifted drag has moved away from there.
    moved: Cell<bool>,
    /// Markie patch (lane G): the lift is of selected text.
    text_lifted: Cell<bool>,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUIDragDropDelegate"]
    #[ivars = DragDropState]
    pub(super) struct DragDropDelegate;

    unsafe impl NSObjectProtocol for DragDropDelegate {}

    unsafe impl UIDropInteractionDelegate for DragDropDelegate {
        #[unsafe(method(dropInteraction:canHandleSession:))]
        fn can_handle(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) -> bool {
            self.can_handle_impl(_interaction, session)
        }

        #[unsafe(method(dropInteraction:sessionDidEnter:))]
        fn session_did_enter(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) {
            self.session_did_enter_impl(_interaction, session)
        }

        #[unsafe(method_id(dropInteraction:sessionDidUpdate:))]
        fn session_did_update(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) -> Retained<UIDropProposal> {
            self.session_did_update_impl(_interaction, session)
        }

        #[unsafe(method(dropInteraction:sessionDidExit:))]
        fn session_did_exit(
            &self,
            _interaction: &UIDropInteraction,
            _session: &ProtocolObject<dyn UIDropSession>,
        ) {
            self.session_did_exit_impl(_interaction, _session)
        }

        #[unsafe(method(dropInteraction:performDrop:))]
        fn perform_drop(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) {
            self.perform_drop_impl(_interaction, session)
        }

        #[unsafe(method(dropInteraction:concludeDrop:))]
        fn conclude_drop(
            &self,
            _interaction: &UIDropInteraction,
            _session: &ProtocolObject<dyn UIDropSession>,
        ) {
            self.conclude_drop_impl(_interaction, _session)
        }
    }

    unsafe impl UIDragInteractionDelegate for DragDropDelegate {
        #[unsafe(method_id(dragInteraction:itemsForBeginningSession:))]
        fn items_for_beginning(
            &self,
            _interaction: &UIDragInteraction,
            session: &ProtocolObject<dyn UIDragSession>,
        ) -> Retained<NSArray<UIDragItem>> {
            self.items_for_beginning_impl(_interaction, session)
        }

        #[unsafe(method_id(dragInteraction:previewForLiftingItem:session:))]
        fn preview_for_lifting(
            &self,
            _interaction: &UIDragInteraction,
            item: &UIDragItem,
            session: &ProtocolObject<dyn UIDragSession>,
        ) -> Option<Retained<UITargetedDragPreview>> {
            self.preview_for_lifting_impl(_interaction, item, session)
        }

        #[unsafe(method(dragInteraction:sessionIsRestrictedToDraggingApplication:))]
        fn restricted(
            &self,
            _interaction: &UIDragInteraction,
            _session: &ProtocolObject<dyn UIDragSession>,
        ) -> bool {
            self.restricted_impl(_interaction, _session)
        }

        // Markie patch (lane F, ENG-9433): see `lift_cancelled`.
        #[unsafe(method(dragInteraction:willAnimateLiftWithAnimator:session:))]
        fn will_animate_lift(
            &self,
            _interaction: &UIDragInteraction,
            animator: &ProtocolObject<dyn objc2_ui_kit::UIDragAnimating>,
            _session: &ProtocolObject<dyn UIDragSession>,
        ) {
            self.watch_lift(animator)
        }

        // Markie patch (lane G): trace where a drag out stops.
        #[unsafe(method(dragInteraction:sessionWillBegin:))]
        fn session_will_begin(
            &self,
            _interaction: &UIDragInteraction,
            _session: &ProtocolObject<dyn UIDragSession>,
        ) {
            super::trace::trace!("drag out: session will begin");
        }

        #[unsafe(method(dragInteraction:sessionDidMove:))]
        fn session_did_move(
            &self,
            _interaction: &UIDragInteraction,
            session: &ProtocolObject<dyn UIDragSession>,
        ) {
            self.session_did_move_impl(session)
        }

        // Markie patch (lane G): trace where a drag out stops.
        #[unsafe(method(dragInteraction:session:willEndWithOperation:))]
        fn session_will_end(
            &self,
            _interaction: &UIDragInteraction,
            _session: &ProtocolObject<dyn UIDragSession>,
            operation: UIDropOperation,
        ) {
            super::trace::trace!("drag out: session will end with {operation:?}");
        }

        #[unsafe(method(dragInteraction:item:willAnimateCancelWithAnimator:))]
        fn item_will_cancel(
            &self,
            _interaction: &UIDragInteraction,
            _item: &UIDragItem,
            _animator: &objc2::runtime::AnyObject,
        ) {
            super::trace::trace!("drag out: lift cancelled");
        }

        #[unsafe(method(dragInteraction:session:didEndWithOperation:))]
        fn did_end(
            &self,
            _interaction: &UIDragInteraction,
            _session: &ProtocolObject<dyn UIDragSession>,
            _operation: UIDropOperation,
        ) {
            self.did_end_impl(_interaction, _session, _operation)
        }
    }
);

impl DragDropDelegate {
    fn can_handle_impl(
        &self,
        _interaction: &UIDropInteraction,
        session: &ProtocolObject<dyn UIDropSession>,
    ) -> bool {
        if self.is_own_file_drag(session) {
            return true;
        }
        session
            .items()
            .iter()
            .any(|item| carries_a_file(&item.itemProvider()))
    }

    fn session_did_enter_impl(
        &self,
        _interaction: &UIDropInteraction,
        session: &ProtocolObject<dyn UIDropSession>,
    ) {
        let Some(window) = self.window() else { return };
        let position = location(session, &window);
        let paths = if self.is_own_file_drag(session) {
            self.ivars().outgoing.borrow().clone().unwrap_or_default()
        } else {
            placeholder_paths(session)
        };
        self.ivars().entered.set(true);
        window.dispatch_input(PlatformInput::FileDrop(FileDropEvent::Entered {
            position,
            paths: ExternalPaths(paths.into()),
        }));
    }

    fn session_did_update_impl(
        &self,
        _interaction: &UIDropInteraction,
        session: &ProtocolObject<dyn UIDropSession>,
    ) -> Retained<UIDropProposal> {
        let mtm = MainThreadMarker::from(self);
        let operation = match self.window() {
            Some(window) if self.ivars().entered.get() => {
                let position = location(session, &window);
                let delivered = window
                    .dispatch_input(PlatformInput::FileDrop(FileDropEvent::Pending { position }))
                    .is_some();
                match (delivered, self.is_own_file_drag(session)) {
                    (false, _) => UIDropOperation::Cancel,
                    (true, true) => UIDropOperation::Move,
                    (true, false) => UIDropOperation::Copy,
                }
            }
            _ => UIDropOperation::Cancel,
        };
        UIDropProposal::initWithDropOperation(UIDropProposal::alloc(mtm), operation)
    }

    fn session_did_exit_impl(
        &self,
        _interaction: &UIDropInteraction,
        _session: &ProtocolObject<dyn UIDropSession>,
    ) {
        self.exit();
    }

    fn perform_drop_impl(
        &self,
        _interaction: &UIDropInteraction,
        session: &ProtocolObject<dyn UIDropSession>,
    ) {
        let Some(window) = self.window() else { return };
        let position = location(session, &window);
        if self.is_own_file_drag(session) {
            // GPUI restored its internal drag on `Entered`; drop it.
            self.ivars().submitted_local.set(true);
            window.dispatch_input(PlatformInput::FileDrop(FileDropEvent::Submit { position }));
            return;
        }
        // Clear the placeholder drag, then deliver the real files once loaded.
        self.exit();
        let loads: Vec<_> = session
            .items()
            .iter()
            .enumerate()
            .filter(|(_, item)| carries_a_file(&item.itemProvider()))
            .map(|(index, item)| load_item(&item.itemProvider(), index))
            .collect();
        let Some(executor) = window.foreground_executor() else {
            return;
        };
        let window_ref = self.ivars().window.0.borrow().clone();
        executor
            .spawn(async move {
                let mut paths = Vec::new();
                for load in loads {
                    if let Ok(Some(path)) = load.await {
                        paths.push(path);
                    }
                }
                let Some(window) = window_ref.upgrade() else {
                    return;
                };
                if paths.is_empty() {
                    log::warn!("GPUI iOS: no dropped item could be loaded as a file");
                    return;
                }
                window.dispatch_input(PlatformInput::FileDrop(FileDropEvent::Entered {
                    position,
                    paths: ExternalPaths(paths.into()),
                }));
                window.dispatch_input(PlatformInput::FileDrop(FileDropEvent::Submit { position }));
                window.dispatch_input(PlatformInput::FileDrop(FileDropEvent::Exited));
            })
            .detach();
    }

    fn conclude_drop_impl(
        &self,
        _interaction: &UIDropInteraction,
        _session: &ProtocolObject<dyn UIDropSession>,
    ) {
        if self.ivars().submitted_local.replace(false) {
            self.exit();
        }
    }

    fn items_for_beginning_impl(
        &self,
        _interaction: &UIDragInteraction,
        session: &ProtocolObject<dyn UIDragSession>,
    ) -> Retained<NSArray<UIDragItem>> {
        let mtm = MainThreadMarker::from(self);
        let Some(window) = self.window() else {
            return NSArray::new();
        };
        let position = location(session, &window);
        if let Some(text) = selected_text_at(&window, position) {
            let text = NSString::from_str(&text);
            let provider = NSItemProvider::initWithObject(
                NSItemProvider::alloc(),
                ProtocolObject::from_ref(&*text),
            );
            let item = UIDragItem::initWithItemProvider(UIDragItem::alloc(mtm), &provider);
            super::trace::trace!("drag out: lift at {position:?} drags the selected text");
            self.ivars().text_lifted.set(true);
            return NSArray::from_retained_slice(&[item]);
        }
        // Over editable text without a selection, a long press belongs to
        // the editor (caret, word selection), not to a drag.
        if window
            .with_input_handler(|handler| handler.character_index_for_point(position))
            .flatten()
            .is_some()
        {
            return NSArray::new();
        }
        let Some(payload) = self.probe(&window, position) else {
            super::trace::trace!("drag out: lift at {position:?} found nothing to drag");
            return NSArray::new();
        };
        let ExternalDragPayload::Files(files) = payload;
        let mut paths = Vec::new();
        let mut items = Vec::new();
        for (path, is_directory) in files.entries() {
            let url = NSURL::fileURLWithPath_isDirectory(
                &NSString::from_str(&path.to_string_lossy()),
                *is_directory,
            );
            let Some(provider) = (unsafe {
                NSItemProvider::initWithContentsOfURL(NSItemProvider::alloc(), Some(&url))
            }) else {
                continue;
            };
            if let Some(name) = path.file_name() {
                provider.setSuggestedName(Some(&NSString::from_str(&name.to_string_lossy())));
            }
            items.push(UIDragItem::initWithItemProvider(
                UIDragItem::alloc(mtm),
                &provider,
            ));
            paths.push(path.clone());
        }
        if items.is_empty() {
            // GPUI handed its drag over; take it back.
            window.dispatch_input(PlatformInput::FileDrop(FileDropEvent::Ended));
            return NSArray::new();
        }
        super::trace::trace!("drag out: lift at {position:?} drags {paths:?}");
        self.ivars().outgoing.replace(Some(paths));
        self.ivars().lifted_at.set(Some(position));
        self.ivars().moved.set(false);
        NSArray::from_retained_slice(&items)
    }

    fn preview_for_lifting_impl(
        &self,
        _interaction: &UIDragInteraction,
        item: &UIDragItem,
        session: &ProtocolObject<dyn UIDragSession>,
    ) -> Option<Retained<UITargetedDragPreview>> {
        let mtm = MainThreadMarker::from(self);
        let window = self.window()?;
        let view = window.metal_view();
        // GPUI draws the whole window in one view: lift a small tag with
        // the item's name, not a snapshot of the window.
        let name = item
            .itemProvider()
            .suggestedName()
            .map(|name| name.to_string())
            .unwrap_or_else(|| "Text".to_string());
        let label = UILabel::initWithFrame(
            UILabel::alloc(mtm),
            CGRect::new(CGPoint::ZERO, CGSize::new(220., 44.)),
        );
        label.setText(Some(&NSString::from_str(&format!("  {name}  "))));
        label.sizeToFit();
        let mut frame = label.frame();
        frame.size.height = 44.;
        frame.size.width = frame.size.width.clamp(80., 320.);
        label.setFrame(frame);
        label.setBackgroundColor(Some(&UIColor::secondarySystemBackgroundColor()));
        unsafe { label.setTextColor(Some(&UIColor::labelColor())) };
        label.setTextAlignment(objc2_ui_kit::NSTextAlignment::Center);
        let center = session.locationInView(view);
        let target = UIDragPreviewTarget::initWithContainer_center(
            UIDragPreviewTarget::alloc(mtm),
            view,
            center,
        );
        let parameters = UIDragPreviewParameters::init(UIDragPreviewParameters::alloc(mtm));
        Some(UITargetedDragPreview::initWithView_parameters_target(
            UITargetedDragPreview::alloc(mtm),
            &label,
            &parameters,
            &target,
        ))
    }

    fn restricted_impl(
        &self,
        _interaction: &UIDragInteraction,
        _session: &ProtocolObject<dyn UIDragSession>,
    ) -> bool {
        false
    }

    fn did_end_impl(
        &self,
        _interaction: &UIDragInteraction,
        _session: &ProtocolObject<dyn UIDragSession>,
        _operation: UIDropOperation,
    ) {
        // Markie patch (lane F): the drag ran its course; see `lift_cancelled`.
        self.ivars().lifted_at.take();
        self.ivars().text_lifted.set(false);
        if self.ivars().outgoing.take().is_some()
            && let Some(window) = self.window()
        {
            window.dispatch_input(PlatformInput::FileDrop(FileDropEvent::Ended));
        }
    }
}

impl DragDropDelegate {
    /// Markie patch (lane F, ENG-9433): the lift takes the long press from
    /// GPUI (both wait half a second, and the lift cancels GPUI's touch), so
    /// an element that drags files never sees a long press. A lift let go
    /// before the drag moves, which UIKit reports as a lift animation that
    /// ends where it started, is that long press: it ends GPUI's drag and
    /// opens the element's context menu, as a right click does. A lift that
    /// moves is a drag, as before.
    fn session_did_move_impl(&self, session: &ProtocolObject<dyn UIDragSession>) {
        let state = self.ivars();
        if let (Some(at), Some(window)) = (state.lifted_at.get(), self.window())
            && !released_in_place(at, location(session, &window))
        {
            state.moved.set(true);
        }
    }

    fn watch_lift(&self, animator: &ProtocolObject<dyn objc2_ui_kit::UIDragAnimating>) {
        use objc2::Message;
        use objc2_ui_kit::UIDragAnimating;
        let this = self.retain();
        let block = RcBlock::new(move |position: objc2_ui_kit::UIViewAnimatingPosition| {
            // `Start`: the lift was reversed, so no drag began.
            if position == objc2_ui_kit::UIViewAnimatingPosition::Start {
                this.lift_cancelled();
            }
        });
        animator.addCompletion(&block);
    }

    fn lift_cancelled(&self) {
        let state = self.ivars();
        // Markie patch (lane G): selected text let go where it was lifted
        // shows the edit menu again, as in a stock text view.
        if state.text_lifted.replace(false) {
            if let Some(window) = self.window() {
                window.present_text_edit_menu_later();
            }
            return;
        }
        let Some(at) = state.lifted_at.take() else {
            return;
        };
        if state.moved.replace(false) || state.outgoing.take().is_none() {
            return;
        }
        let Some(window) = self.window() else {
            return;
        };
        window.dispatch_input(PlatformInput::FileDrop(FileDropEvent::Ended));
        secondary_press(&window, at);
    }

    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DragDropState::default());
        unsafe { msg_send![super(this), init] }
    }

    fn window(&self) -> Option<std::rc::Rc<IosWindowState>> {
        self.ivars().window.0.borrow().upgrade()
    }

    fn is_own_file_drag(&self, session: &ProtocolObject<dyn UIDropSession>) -> bool {
        session.localDragSession().is_some() && self.ivars().outgoing.borrow().is_some()
    }

    fn exit(&self) {
        if self.ivars().entered.replace(false)
            && let Some(window) = self.window()
        {
            window.dispatch_input(PlatformInput::FileDrop(FileDropEvent::Exited));
        }
    }

    /// Replays the lift as a press and a move out of the window. An element
    /// that drags files makes GPUI call `start_external_drag`, which lands in
    /// [`Self::offer`].
    fn probe(
        &self,
        window: &IosWindowState,
        position: Point<Pixels>,
    ) -> Option<ExternalDragPayload> {
        let state = self.ivars();
        state.offered.replace(None);
        state.probing.set(true);
        let modifiers = Modifiers::default();
        window.dispatch_input(PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: 1,
            first_mouse: false,
        }));
        for step in [Point::new(position.x + px(8.), position.y), OUTSIDE] {
            window.dispatch_input(PlatformInput::MouseMove(MouseMoveEvent {
                position: step,
                pressed_button: Some(MouseButton::Left),
                modifiers,
            }));
        }
        state.probing.set(false);
        let offered = state.offered.take();
        if offered.is_none() {
            // Nothing drags files here: release outside, so no click fires.
            window.dispatch_input(PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: OUTSIDE,
                modifiers,
                click_count: 1,
            }));
        }
        offered
    }

    /// `PlatformWindow::can_start_external_drag`: only while a lift probes.
    pub(super) fn can_offer(&self) -> bool {
        self.ivars().probing.get()
    }

    /// `PlatformWindow::start_external_drag`.
    pub(super) fn offer(&self, payload: &ExternalDragPayload) -> bool {
        let state = self.ivars();
        if !state.probing.get() {
            return false;
        }
        let ExternalDragPayload::Files(files) = payload;
        if files.entries().is_empty() {
            return false;
        }
        state.offered.replace(Some(payload.clone()));
        true
    }
}

/// The interactions on one GPUI view, kept alive with its window.
pub(super) struct DragDrop {
    pub(super) delegate: Retained<DragDropDelegate>,
    _drop: Retained<UIDropInteraction>,
    _drag: Retained<UIDragInteraction>,
}

pub(super) fn install(window: &std::rc::Rc<IosWindowState>, view: &UIView) -> DragDrop {
    let mtm = MainThreadMarker::from(view);
    let delegate = DragDropDelegate::new(mtm);
    *delegate.ivars().window.0.borrow_mut() = std::rc::Rc::downgrade(window);
    let drop = UIDropInteraction::initWithDelegate(
        UIDropInteraction::alloc(mtm),
        ProtocolObject::from_ref(&*delegate),
    );
    let drag = UIDragInteraction::initWithDelegate(
        UIDragInteraction::alloc(mtm),
        ProtocolObject::from_ref(&*delegate),
    );
    drag.setEnabled(true);
    view.addInteraction(ProtocolObject::from_ref(&*drop));
    view.addInteraction(ProtocolObject::from_ref(&*drag));
    DragDrop {
        delegate,
        _drop: drop,
        _drag: drag,
    }
}

/// Markie patch (lane F): how far a lifted finger may move and still count
/// as a long press in place rather than a drag.
const IN_PLACE: f32 = 12.;

fn released_in_place(lifted: Point<Pixels>, released: Point<Pixels>) -> bool {
    (released.x - lifted.x).abs() <= px(IN_PLACE) && (released.y - lifted.y).abs() <= px(IN_PLACE)
}

/// Markie patch (lane F): a right click at `at`, which GPUI elements answer
/// with their context menu.
fn secondary_press(window: &IosWindowState, at: Point<Pixels>) {
    let modifiers = Modifiers::default();
    window.dispatch_input(PlatformInput::MouseDown(MouseDownEvent {
        button: MouseButton::Right,
        position: at,
        modifiers,
        click_count: 1,
        first_mouse: false,
    }));
    window.dispatch_input(PlatformInput::MouseUp(MouseUpEvent {
        button: MouseButton::Right,
        position: at,
        modifiers,
        click_count: 1,
    }));
}

fn location(
    session: &ProtocolObject<impl UIDragDropSession + ?Sized>,
    window: &IosWindowState,
) -> Point<Pixels> {
    let point = session.locationInView(window.metal_view());
    Point::new(px(point.x as f32), px(point.y as f32))
}

/// Whether a dropped item can become a file: anything the source names or
/// offers in place, and any content that is not bare text. A text selection
/// dragged from another app is not a file drop.
fn carries_a_file(provider: &NSItemProvider) -> bool {
    if provider.suggestedName().is_some() {
        return true;
    }
    if provider
        .registeredTypeIdentifiersWithFileOptions(NSItemProviderFileOptions::OpenInPlace)
        .count()
        > 0
    {
        return true;
    }
    provider.registeredTypeIdentifiers().iter().any(|id| {
        UTType::typeWithIdentifier(&id).is_some_and(|ty| !ty.conformsToType(unsafe { UTTypeText }))
    })
}

fn preferred_extension(provider: &NSItemProvider) -> Option<String> {
    let id = provider.registeredTypeIdentifiers().firstObject()?;
    let ty = UTType::typeWithIdentifier(&id)?;
    ty.preferredFilenameExtension().map(|ext| ext.to_string())
}

/// What GPUI sees while a drop hovers: the items' names in a folder that
/// does not exist yet.
fn placeholder_paths(session: &ProtocolObject<dyn UIDropSession>) -> Vec<PathBuf> {
    let dir = std::env::temp_dir().join("GPUIDrop").join("pending");
    session
        .items()
        .iter()
        .enumerate()
        .filter(|(_, item)| carries_a_file(&item.itemProvider()))
        .map(|(index, item)| {
            let provider = item.itemProvider();
            let name = provider.suggestedName().map(|name| name.to_string());
            dir.join(dropped_file_name(
                name.as_deref(),
                preferred_extension(&provider).as_deref(),
                index,
            ))
        })
        .collect()
}

/// Loads one dropped item as a file: in place when the source allows it,
/// otherwise a copy in our temporary folder (UIKit deletes its own copy when
/// the completion handler returns).
fn load_item(provider: &NSItemProvider, index: usize) -> oneshot::Receiver<Option<PathBuf>> {
    let (tx, rx) = oneshot::channel();
    let tx = Arc::new(Mutex::new(Some(tx)));
    let send = move |path: Option<PathBuf>| {
        if let Some(tx) = tx.lock().ok().and_then(|mut tx| tx.take()) {
            tx.send(path).ok();
        }
    };
    let suggested = provider.suggestedName().map(|name| name.to_string());
    let name = dropped_file_name(
        suggested.as_deref(),
        preferred_extension(provider).as_deref(),
        index,
    );
    let copy_dir = std::env::temp_dir()
        .join("GPUIDrop")
        .join(uuid::Uuid::new_v4().to_string());
    let copy = move |url: &NSURL| -> Option<PathBuf> {
        let source = PathBuf::from(url.path()?.to_string());
        let file_name = source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.clone());
        std::fs::create_dir_all(&copy_dir).ok()?;
        let target = copy_dir.join(crate::files_support::safe_file_name(
            Some(&file_name),
            &name,
        ));
        std::fs::copy(&source, &target)
            .map_err(|error| log::warn!("GPUI iOS: could not copy a dropped file: {error}"))
            .ok()?;
        Some(target)
    };
    let in_place = provider
        .registeredTypeIdentifiersWithFileOptions(NSItemProviderFileOptions::OpenInPlace)
        .firstObject();
    if let Some(type_id) = in_place {
        let block = RcBlock::new(
            move |url: *mut NSURL, is_in_place: Bool, _error: *mut NSError| {
                let path = unsafe { url.as_ref() }.and_then(|url| {
                    if is_in_place.as_bool() {
                        security_scope::hold_off_main(url);
                        url.path().map(|path| PathBuf::from(path.to_string()))
                    } else {
                        copy(url)
                    }
                });
                send(path);
            },
        );
        unsafe {
            provider
                .loadInPlaceFileRepresentationForTypeIdentifier_completionHandler(&type_id, &block)
        };
    } else if let Some(type_id) = provider.registeredTypeIdentifiers().firstObject() {
        let block = RcBlock::new(move |url: *mut NSURL, _error: *mut NSError| {
            send(unsafe { url.as_ref() }.and_then(&copy));
        });
        unsafe {
            provider.loadFileRepresentationForTypeIdentifier_completionHandler(&type_id, &block)
        };
    } else {
        send(None);
    }
    rx
}

/// The selected text, when `position` is on the selection.
fn selected_text_at(window: &IosWindowState, position: Point<Pixels>) -> Option<String> {
    window
        .with_input_handler(|handler| {
            let selection = handler.selected_text_range(false)?;
            if selection.range.is_empty() {
                return None;
            }
            // Some views report only a caret-sized rect for a selection, so
            // also take the box from its first to its last character.
            let range = selection.range.clone();
            let mut rects = handler.selection_bounds_for_range(range.clone());
            rects.extend(handler.bounds_for_range(range.clone()));
            rects.extend(handler.bounds_for_range(range.start..range.start));
            rects.extend(handler.bounds_for_range(range.end..range.end));
            let mut span = rects.first().copied()?;
            for rect in &rects[1..] {
                span = span.union(rect);
            }
            if !span.contains(&position) {
                return None;
            }
            let mut adjusted = None;
            handler
                .text_for_range(selection.range, &mut adjusted)
                .filter(|text| !text.is_empty())
        })
        .flatten()
}
