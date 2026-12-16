//! iOS Window implementation using UIWindow and UIViewController.
//!
//! iOS windows are fundamentally different from desktop windows:
//! - Always fullscreen (or split-screen on iPad)
//! - No title bar or window chrome
//! - Touch-based input
//! - Safe area insets for notch/home indicator
//!
//! The window is backed by a UIWindow containing a UIViewController
//! whose view hosts a CAMetalLayer.

use super::events::*;
// Markie patch: hardware keys.
use crate::keys::{self, HeldModifiers, PressRoute};
use objc2_foundation::NSCopying;
use objc2_ui_kit::{UICoordinateSpace, UIKeyModifierFlags, UIPress, UIPressesEvent};
use std::collections::HashMap;
// Markie patch: iOS text selection.
use super::text_input::{self, TextInputView};
use super::text_selection::{self, EditCommand, TextGesture};
// Markie patch (lane G): selection autoscroll.
use crate::selection_support;
// Markie patch (lane K): room for the keyboard.
use crate::keyboard_support;
use gpui::{ScrollDelta, ScrollEvent, ScrollSource};
use super::{CallbackSlot, IosDisplay, platform::IosPlatformState};
use gpui::{
    AnyWindowHandle, BackGestureEvent, BackGesturePhase, Bounds, Capslock, Corners, DevicePixels,
    DispatchEventResult, DisplayId, Edges, GpuSpecs, KeyDownEvent, KeyUpEvent, Keystroke,
    Modifiers, ModifiersChangedEvent, Pixels, PlatformAtlas, Task,
    PlatformDisplay, PlatformInput, PlatformInputHandler, PlatformWindow, Point, PromptButton,
    PromptLevel, RequestFrameOptions, Scene, Size, TextInputConfiguration, TextInputStateChange,
    TouchEvent, TouchId, TouchPhase, WindowAppearance, WindowBackgroundAppearance, WindowBounds,
    WindowControlArea, WindowInsets, WindowParams, WindowVisibility, px, size,
};
use gpui_apple::{
    main_thread_marker,
    metal_renderer::{Context as MetalContext, MetalRenderer},
};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject, Sel};
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSNotification, NSNotificationCenter, NSObjectProtocol, NSSet, NSValue,
};
use objc2_quartz_core::CAMetalLayer;
use objc2_ui_kit::{
    NSValueUIGeometryExtensions, UIKeyboardFrameEndUserInfoKey,
    UIKeyboardWillChangeFrameNotification, UIKeyboardWillHideNotification, UIStatusBarStyle,
};
use objc2_ui_kit::{
    UICornerConfiguration, UICornerRadius, UIEvent, UIGestureRecognizer,
    UIGestureRecognizerDelegate, UIPanGestureRecognizer, UIPinchGestureRecognizer, UIRectCorner, UIRectEdge, UIScreen,
    UIScreenEdgePanGestureRecognizer, UIScrollTypeMask, UITouch, UITraitCollection,
    UITraitEnvironment, UIUserInterfaceLayoutDirection, UIUserInterfaceStyle, UIView,
    UIViewAutoresizing, UIViewController, UIWindow, UIWindowScene,
};
use parking_lot::Mutex;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, UiKitDisplayHandle, UiKitWindowHandle};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr::NonNull,
    rc::{Rc, Weak},
    sync::Arc,
};

const KEYBOARD_DISMISS_DISTANCE: Pixels = px(24.);

/// Markie patch (lane K): how many times a caret the keyboard hid is
/// scrolled toward view, should the first scroll fall short.
const CARET_REVEAL_PASSES: u8 = 2;

/// Markie patch (lane G): seconds between selection autoscroll steps.
const TEXT_AUTOSCROLL_INTERVAL: f64 = 1. / 30.;

/// Markie patch (lane G): a handle or loupe drag in progress: where the
/// finger is, where it began, and the selection end that stays put (none for
/// a caret).
#[derive(Clone, Copy, Debug)]
struct TextDrag {
    position: Point<Pixels>,
    began: Point<Pixels>,
    anchor: Option<usize>,
}

#[derive(Clone, Copy)]
struct KeyboardDismissTouch {
    id: TouchId,
    start_position: Point<Pixels>,
}

/// Global storage for the current status bar style.
/// 0 = default (dark content), 1 = light content.
/// Accessed from the main thread only.
static STATUS_BAR_STYLE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[derive(Default)]
pub(super) struct WindowReference(pub(super) RefCell<Weak<IosWindowState>>);

impl WindowReference {
    pub(super) fn with_window<R>(&self, callback: impl FnOnce(&IosWindowState) -> R) -> Option<R> {
        let window = self.0.borrow().upgrade()?;
        // Keep callback storage and native objects alive even if the callback
        // synchronously closes the platform window.
        Some(callback(&window))
    }
}

define_class!(
    #[unsafe(super = UIViewController)]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUIViewController"]
    #[ivars = WindowReference]
    struct ViewController;

    impl ViewController {
        #[unsafe(method(preferredStatusBarStyle))]
        fn preferred_status_bar_style(&self) -> UIStatusBarStyle {
            let style = STATUS_BAR_STYLE.load(std::sync::atomic::Ordering::Relaxed);
            if style == 1 {
                UIStatusBarStyle::LightContent
            } else {
                UIStatusBarStyle::DarkContent
            }
        }

        #[unsafe(method(viewDidLayoutSubviews))]
        fn view_did_layout_subviews(&self) {
            unsafe {
                let _: () = msg_send![super(self), viewDidLayoutSubviews];
            }
            self.ivars().with_window(IosWindowState::handle_layout_change);
        }
    }
);

impl ViewController {
    fn new(main_thread: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main_thread).set_ivars(WindowReference::default());
        unsafe { msg_send![super(this), init] }
    }
}

/// Set the iOS status bar content style (light or dark text/icons).
///
/// This updates the stored style and asks the root view controller
/// to re-query `preferredStatusBarStyle`.
pub fn set_status_bar_style(style: crate::StatusBarContentStyle) {
    use crate::StatusBarContentStyle;

    let value = match style {
        StatusBarContentStyle::Light => 1,
        StatusBarContentStyle::Dark => 0,
    };
    STATUS_BAR_STYLE.store(value, std::sync::atomic::Ordering::Relaxed);

    // This public free function predates explicit platform ownership.
    // Keep its single-application behavior without making runtime events global.
    if let Some(platform) = super::application::current_platform() {
        platform.application.with_windows(|window| {
            window.view_controller.setNeedsStatusBarAppearanceUpdate();
        });
    }
}

define_class!(
    #[unsafe(super = UIView)]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUIMetalView"]
    #[ivars = WindowReference]
    struct MetalView;

    unsafe impl NSObjectProtocol for MetalView {}

    impl MetalView {
        #[unsafe(method(layerClass))]
        fn layer_class() -> &'static AnyClass {
            CAMetalLayer::class()
        }

        // This callback also covers iOS 15/16, before UIKit's trait-registration API.
        #[unsafe(method(traitCollectionDidChange:))]
        fn trait_collection_did_change(&self, previous: Option<&UITraitCollection>) {
            unsafe {
                let _: () = msg_send![super(self), traitCollectionDidChange: previous];
                if self
                    .traitCollection()
                    .hasDifferentColorAppearanceComparedToTraitCollection(previous)
                {
                    self.ivars()
                        .with_window(IosWindowState::notify_appearance_changed);
                }
            }
        }

        #[unsafe(method(touchesBegan:withEvent:))]
        fn touches_began(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            self.handle_touches(touches, event);
        }

        #[unsafe(method(touchesMoved:withEvent:))]
        fn touches_moved(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            self.handle_touches(touches, event);
        }

        #[unsafe(method(touchesEnded:withEvent:))]
        fn touches_ended(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            self.handle_touches(touches, event);
        }

        #[unsafe(method(touchesCancelled:withEvent:))]
        fn touches_cancelled(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            self.handle_touches(touches, event);
        }

        // Markie patch: the Metal view holds the keyboard focus when no text
        // field does, so hardware keys and menu shortcuts reach GPUI.
        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(pressesBegan:withEvent:))]
        fn presses_began(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            // Presses the text input view passed on arrive here too; GPUI
            // has already seen them.
            let rest = if self.ivars().with_window(|window| window.text_input_view.isFirstResponder()).unwrap_or(false) {
                Some(presses.copy())
            } else {
                presses_for_uikit(self.ivars(), presses, PressPhase::Began)
            };
            if let Some(rest) = rest {
                unsafe { let _: () = msg_send![super(self), pressesBegan: &*rest, withEvent: event]; }
            }
        }

        #[unsafe(method(pressesEnded:withEvent:))]
        fn presses_ended(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            // Presses the text input view passed on arrive here too; GPUI
            // has already seen them.
            let rest = if self.ivars().with_window(|window| window.text_input_view.isFirstResponder()).unwrap_or(false) {
                Some(presses.copy())
            } else {
                presses_for_uikit(self.ivars(), presses, PressPhase::Ended)
            };
            if let Some(rest) = rest {
                unsafe { let _: () = msg_send![super(self), pressesEnded: &*rest, withEvent: event]; }
            }
        }

        #[unsafe(method(pressesCancelled:withEvent:))]
        fn presses_cancelled(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            // Presses the text input view passed on arrive here too; GPUI
            // has already seen them.
            let rest = if self.ivars().with_window(|window| window.text_input_view.isFirstResponder()).unwrap_or(false) {
                Some(presses.copy())
            } else {
                presses_for_uikit(self.ivars(), presses, PressPhase::Ended)
            };
            if let Some(rest) = rest {
                unsafe { let _: () = msg_send![super(self), pressesCancelled: &*rest, withEvent: event]; }
            }
        }

        #[unsafe(method(handleScroll:))]
        fn handle_scroll(&self, recognizer: &UIPanGestureRecognizer) {
            self.ivars()
                .with_window(|window| window.handle_scroll(recognizer));
        }

        // Markie patch (lane H): a two-finger pinch.
        #[unsafe(method(handlePinch:))]
        fn handle_pinch(&self, recognizer: &UIPinchGestureRecognizer) {
            self.ivars()
                .with_window(|window| window.handle_pinch(recognizer));
        }

        // Markie patch: iOS text selection (text_selection.rs).
        #[unsafe(method(handleTextLoupe:))]
        fn handle_text_loupe(&self, recognizer: &UIGestureRecognizer) {
            self.ivars()
                .with_window(|window| window.handle_text_loupe(recognizer));
        }

        // Markie patch (lane G): a handle or loupe drag, for autoscroll.
        #[unsafe(method(handleTextDrag:))]
        fn handle_text_drag(&self, recognizer: &UIGestureRecognizer) {
            self.ivars()
                .with_window(|window| window.handle_text_drag(recognizer));
        }

        #[unsafe(method(textAutoscrollTick))]
        fn text_autoscroll_tick(&self) {
            self.ivars()
                .with_window(IosWindowState::text_autoscroll_tick);
        }

        #[unsafe(method(presentTextEditMenuIfSelected))]
        fn present_text_edit_menu_if_selected(&self) {
            self.ivars()
                .with_window(IosWindowState::present_text_edit_menu_if_selected);
        }

        #[unsafe(method(presentTextEditMenu))]
        fn present_text_edit_menu(&self) {
            self.ivars()
                .with_window(IosWindowState::present_text_edit_menu);
        }

        // Markie patch (lane K): after the frame laid out above the keyboard.
        #[unsafe(method(revealCaretAboveKeyboard))]
        fn reveal_caret_above_keyboard(&self) {
            self.ivars()
                .with_window(IosWindowState::reveal_caret_above_keyboard);
        }

        // Markie patch: UITextInteraction validates its own edit menu against
        // the view it is installed on, so the commands forward to the text input.
        #[unsafe(method(canPerformAction:withSender:))]
        fn can_perform_action(&self, action: Sel, sender: Option<&AnyObject>) -> bool {
            match text_input::edit_command(action) {
                Some(command) => self
                    .ivars()
                    .with_window(|window| window.text_input_view.can_perform(command))
                    .unwrap_or(false),
                None => unsafe { msg_send![super(self), canPerformAction: action, withSender: sender] },
            }
        }

        #[unsafe(method(cut:))]
        fn cut(&self, _sender: Option<&AnyObject>) {
            self.ivars().with_window(|window| window.perform_edit_command(EditCommand::Cut));
        }

        #[unsafe(method(copy:))]
        fn copy_selection(&self, _sender: Option<&AnyObject>) {
            self.ivars().with_window(|window| window.perform_edit_command(EditCommand::Copy));
        }

        #[unsafe(method(paste:))]
        fn paste(&self, _sender: Option<&AnyObject>) {
            self.ivars().with_window(|window| window.perform_edit_command(EditCommand::Paste));
        }

        #[unsafe(method(selectAll:))]
        fn select_all(&self, _sender: Option<&AnyObject>) {
            self.ivars().with_window(|window| window.perform_edit_command(EditCommand::SelectAll));
        }

        #[unsafe(method(handleBackGesture:))]
        fn handle_back_gesture(&self, recognizer: &UIScreenEdgePanGestureRecognizer) {
            self.ivars()
                .with_window(|window| window.handle_back_gesture(recognizer));
        }
    }

    unsafe impl UIGestureRecognizerDelegate for MetalView {
        // The back-gesture recognizer uses this view as its delegate. UIKit
        // also calls this, as `UIView`'s method, for every recognizer on the
        // view.
        // Markie patch: route each recognizer to its own rule, so the text
        // interaction's gestures and trackpad scrolling are not refused by the
        // back gesture's rule.
        #[unsafe(method(gestureRecognizerShouldBegin:))]
        fn gesture_recognizer_should_begin(&self, recognizer: &UIGestureRecognizer) -> bool {
            self.ivars()
                .with_window(|window| window.gesture_should_begin(recognizer))
                .unwrap_or(false)
        }
    }
);

impl MetalView {
    fn new(frame: CGRect, main_thread: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main_thread).set_ivars(WindowReference::default());
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    fn handle_touches(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
        for touch in touches {
            // Markie patch: UIKit's selection handles and loupe are subviews
            // that pass their touches up the responder chain. Those touches
            // belong to UIKit's gestures, not to GPUI.
            let view: &UIView = self;
            if let Some(hit) = touch.view().filter(|hit| !std::ptr::eq(&**hit, view)) {
                if touch.phase() == objc2_ui_kit::UITouchPhase::Began {
                    super::trace::trace!(
                        "touch at {:?} left to UIKit's {} {:?}",
                        touch.locationInView(Some(view)),
                        hit.class().name().to_string_lossy(),
                        hit.frame()
                    );
                }
                continue;
            }
            self.ivars()
                .with_window(|window| window.handle_touch(&touch, event));
        }
    }
}

pub(crate) struct IosWindow {
    state: Rc<IosWindowState>,
}

impl std::ops::Deref for IosWindow {
    type Target = IosWindowState;

    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

#[allow(clippy::type_complexity)]
pub(crate) struct IosWindowState {
    platform: Weak<IosPlatformState>,
    keyboard_observers:
        RefCell<Vec<Retained<objc2::runtime::ProtocolObject<dyn NSObjectProtocol>>>>,
    /// The UIWindow object
    window: Retained<UIWindow>,
    /// The UIViewController
    view_controller: Retained<ViewController>,
    /// The Metal-backed UIView
    view: Retained<MetalView>,
    /// The hidden text input view for keyboard input
    text_input_view: Retained<TextInputView>,
    /// Markie patch: the recognizers this window owns, and UIKit's text
    /// interaction for iOS selection.
    scroll_recognizer: Retained<UIPanGestureRecognizer>,
    /// Markie patch (lane H): the pinch, and the scale it reported last.
    _pinch_recognizer: Retained<UIPinchGestureRecognizer>,
    pinch_scale: Cell<f64>,
    back_recognizer: Retained<UIScreenEdgePanGestureRecognizer>,
    _text_interaction: Retained<objc2_ui_kit::UITextInteraction>,
    edit_menu: Retained<objc2_ui_kit::UIEditMenuInteraction>,
    /// Markie patch (lane G): orders that menu; the interaction holds it weakly.
    _edit_menu_delegate: Retained<text_selection::EditMenuDelegate>,
    /// Where the long-press loupe started, and whether it has moved since.
    loupe: Cell<Option<(Point<Pixels>, bool)>>,
    /// The focused text under the last touch, as it was when the touch began:
    /// GPUI may move the caret on release, before UIKit's tap asks.
    touch_start_text: RefCell<Option<text_selection::TextHit>>,
    /// A touch that began on the selection or a handle: UIKit's, not GPUI's.
    uikit_touch: Cell<Option<TouchId>>,
    /// Markie patch (ENG-9513): the touch GPUI has, until its end reaches
    /// the view, and the one whose end went to GPUI early for a key
    /// (`release_lifted_tap`), so its late end is dropped.
    gpui_touch_object: RefCell<Option<Retained<UITouch>>>,
    released_tap: Cell<Option<TouchId>>,
    /// Markie patch (lane G): the touch GPUI has (when and where it began),
    /// where and when GPUI's last tap ended, and whether the current touch
    /// continues it into a double or triple tap.
    gpui_touch: Cell<Option<(TouchId, std::time::Instant, Point<Pixels>)>>,
    last_gpui_tap: Cell<Option<(std::time::Instant, Point<Pixels>)>>,
    multi_tap: Cell<bool>,
    /// Markie patch (lane G): the handle or loupe drag in progress, the
    /// recognizers already watched for one, and whether autoscroll runs.
    text_drag: Cell<Option<TextDrag>>,
    watched_text_gestures: RefCell<Vec<usize>>,
    text_autoscrolling: Cell<bool>,
    /// Current bounds in pixels
    bounds: Cell<Bounds<Pixels>>,
    /// Scale factor
    scale_factor: Cell<f32>,
    /// Input handler for text input
    input_handler: CallbackSlot<PlatformInputHandler>,
    request_frame_callback: CallbackSlot<Box<dyn FnMut(RequestFrameOptions)>>,
    force_next_frame: Cell<bool>,
    /// Callback for input events
    input_callback: CallbackSlot<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>,
    /// Callback for active status changes
    active_status_callback: CallbackSlot<Box<dyn FnMut(bool)>>,
    visibility: Cell<WindowVisibility>,
    visibility_callback: CallbackSlot<Box<dyn FnMut(WindowVisibility)>>,
    /// Callback for hover status changes (not really applicable on iOS)
    hover_status_callback: CallbackSlot<Box<dyn FnMut(bool)>>,
    /// Callback for resize events
    resize_callback: CallbackSlot<Box<dyn FnMut(Size<Pixels>, f32)>>,
    display_id: Cell<DisplayId>,
    display_changed_callback: CallbackSlot<Box<dyn FnMut()>>,
    /// Callback for move events (not applicable on iOS)
    moved_callback: CallbackSlot<Box<dyn FnMut()>>,
    /// Callback for should close
    should_close_callback: CallbackSlot<Box<dyn FnMut() -> bool>>,
    /// Callback for hit test
    hit_test_callback: CallbackSlot<Box<dyn FnMut() -> Option<WindowControlArea>>>,
    /// Callback for close
    close_callback: CallbackSlot<Box<dyn FnOnce()>>,
    /// Callback for appearance changes
    appearance_changed_callback: CallbackSlot<Box<dyn FnMut()>>,
    insets_changed_callback: CallbackSlot<Box<dyn FnMut(WindowInsets)>>,
    keyboard_dismiss_touch: Cell<Option<KeyboardDismissTouch>>,
    /// Where the back gesture an element claimed started, while it runs.
    back_gesture_start: Cell<Option<Point<Pixels>>>,
    keyboard_height: Cell<f32>,
    /// Markie patch (lane K): the docked keyboard's frame in its screen's
    /// coordinates, if one is docked on this window's screen.
    keyboard_frame: Cell<Option<CGRect>>,
    /// Markie patch (lane K): how many points at the window's foot the
    /// docked keyboard covers. GPUI's `insets().ime.bottom`.
    keyboard_overlap: Cell<f32>,
    /// Markie patch (lane K): the keyboard grew over the window; once the
    /// text is laid out above it, scroll a caret it hides into view. The
    /// passes left: a second one follows a scroll the editor cut short.
    caret_reveal_passes: Cell<u8>,
    /// Markie patch (lane K): where a tap GPUI is handling ended, for
    /// `release_hold_after_tap`.
    hold_tap: Cell<Option<Point<Pixels>>>,
    /// Current mouse position (from touch)
    mouse_position: Cell<Point<Pixels>>,
    /// Current modifiers
    modifiers: Cell<Modifiers>,
    // Markie patch: hardware keys. The GPUI handle answers `active_window`.
    pub(super) handle: AnyWindowHandle,
    held_modifiers: Cell<HeldModifiers>,
    capslock: Cell<bool>,
    /// Each key held down, by HID usage code: where its key-down went, and
    /// the keystroke its key-up reports.
    presses: RefCell<HashMap<isize, (PressRoute, Option<Keystroke>)>>,
    /// The key GPUI handled that repeats while it is held.
    key_repeat: RefCell<Option<(isize, Task<()>)>>,
    min_size: Option<CGSize>,
    renderer: Mutex<MetalRenderer>,
    /// Markie patch: UIKit drag and drop on the Metal view (drag_drop.rs).
    drag_drop: RefCell<Option<super::drag_drop::DragDrop>>,
    /// Markie patch: a drag source for UI tests (test_drag_source.rs).
    test_drag_source: RefCell<Option<super::test_drag_source::TestSource>>,
    /// Markie patch (lane G): a drop target for UI tests (test_drop_target.rs).
    test_drop_target: RefCell<Option<super::test_drop_target::TestTarget>>,
}

impl IosWindow {
    #[allow(deprecated)] // Window construction can precede scene connection.
    pub fn new(
        handle: AnyWindowHandle,
        _params: WindowParams,
        platform: &Rc<IosPlatformState>,
    ) -> anyhow::Result<Self> {
        // Create the window on the main screen
        let screen = IosDisplay::main();
        let screen_bounds = screen.bounds();
        let scale_factor = screen.scale();

        let main_thread = main_thread_marker().expect("UIKit requires the main thread");
        // Create UIWindow
        let window_scene = platform.application.window_scene();
        let window_scene = window_scene.as_deref();
        let (window, screen_bounds_cg, scale) = if let Some(scene) = window_scene {
            let screen = scene.screen();
            // Markie patch: the scene's own size, which Stage Manager and
            // Split View make smaller than the screen.
            let bounds = scene.coordinateSpace().bounds();
            let window = UIWindow::initWithWindowScene(UIWindow::alloc(main_thread), scene);
            window.setFrame(bounds);
            (window, bounds, screen.scale())
        } else {
            let screen = UIScreen::mainScreen(main_thread);
            let bounds = screen.bounds();
            let window = UIWindow::initWithFrame(UIWindow::alloc(main_thread), bounds);
            (window, bounds, screen.scale())
        };

        let metal_frame = CGRect::new(CGPoint::ZERO, screen_bounds_cg.size);
        let view = MetalView::new(metal_frame, main_thread);

        let layer = view.layer();
        layer.setContentsScale(scale);
        let mut renderer = MetalRenderer::from_layer(
            MetalContext::default(),
            layer
                .downcast_ref::<CAMetalLayer>()
                .ok_or_else(|| anyhow::anyhow!("UIKit view must have a CAMetalLayer"))?,
            false,
        )?;
        let pixel_w = (screen_bounds_cg.size.width * scale) as i32;
        let pixel_h = (screen_bounds_cg.size.height * scale) as i32;
        renderer.update_drawable_size(size(DevicePixels(pixel_w), DevicePixels(pixel_h)));

        // Auto-resize the Metal view when the parent view changes size
        // (e.g. rotation). UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight
        view.setAutoresizingMask(
            UIViewAutoresizing::FlexibleWidth | UIViewAutoresizing::FlexibleHeight,
        );

        // Enable user interaction on the Metal view for touch handling
        view.setUserInteractionEnabled(true);
        view.setMultipleTouchEnabled(true);

        // UIKit has no public API for the display's corner radius, but since
        // iOS 26 a view filling the window with a container-concentric corner
        // configuration resolves its radii to the display's. This only sets the
        // layer's corner radius; without `masksToBounds` the Metal drawable is
        // not clipped.
        if reports_corner_radii(&view) {
            view.setCornerConfiguration(&UICornerConfiguration::configurationWithRadius(
                &UICornerRadius::containerConcentricRadius(),
            ));
        }

        // Trackpad and mouse-wheel scrolling reaches UIKit apps only through a
        // pan recognizer that accepts scroll types. With no allowed touch types
        // it never claims finger touches, so those keep reaching `touchesBegan`
        // and GPUI's own recognizer.
        let scroll_target: &AnyObject = &view;
        // SAFETY: `MetalView` implements `handleScroll:` and owns the recognizer.
        let scroll_recognizer = unsafe {
            UIPanGestureRecognizer::initWithTarget_action(
                UIPanGestureRecognizer::alloc(main_thread),
                Some(scroll_target),
                Some(sel!(handleScroll:)),
            )
        };
        scroll_recognizer.setAllowedScrollTypesMask(UIScrollTypeMask::All);
        scroll_recognizer.setAllowedTouchTypes(&NSArray::new());
        scroll_recognizer.setCancelsTouchesInView(false);
        view.addGestureRecognizer(&scroll_recognizer);

        // Markie patch (lane H, ENG-9447): GPUI's portable touch recognizer
        // follows one finger and has no pinch, so UIKit's pinch delivers
        // GPUI's PinchEvent, as a trackpad pinch does on the Mac. When it
        // begins it cancels the fingers' touches, so GPUI drops any pan.
        let pinch_target: &AnyObject = &view;
        // SAFETY: `MetalView` implements `handlePinch:` and owns the recognizer.
        let pinch_recognizer = unsafe {
            UIPinchGestureRecognizer::initWithTarget_action(
                UIPinchGestureRecognizer::alloc(main_thread),
                Some(pinch_target),
                Some(sel!(handlePinch:)),
            )
        };
        view.addGestureRecognizer(&pinch_recognizer);

        // The leading-edge swipe is iOS's back gesture. The delegate lets it
        // begin only when an element claims it; it then cancels the touches it
        // took over, so GPUI's own recognizer abandons any pan it had started.
        let back_target: &AnyObject = &view;
        // SAFETY: `MetalView` implements `handleBackGesture:` and owns the recognizer.
        let back_recognizer = unsafe {
            UIScreenEdgePanGestureRecognizer::initWithTarget_action(
                UIScreenEdgePanGestureRecognizer::alloc(main_thread),
                Some(back_target),
                Some(sel!(handleBackGesture:)),
            )
        };
        back_recognizer.setEdges(
            if view.effectiveUserInterfaceLayoutDirection()
                == UIUserInterfaceLayoutDirection::RightToLeft
            {
                UIRectEdge::Right
            } else {
                UIRectEdge::Left
            },
        );
        back_recognizer.setDelegate(Some(ProtocolObject::from_ref(&*view)));
        view.addGestureRecognizer(&back_recognizer);

        let view_controller = ViewController::new(main_thread);
        view_controller.setView(Some(&view));
        window.setRootViewController(Some(&view_controller));

        // Make the window visible
        window.makeKeyAndVisible();
        // Markie patch: hardware keys reach GPUI through the first responder.
        view.becomeFirstResponder();

        // Create a hidden text input view for keyboard handling.
        // Uses our custom GPUITextInputView which implements UIKeyInput
        // so iOS actually routes keyboard text to us.
        let text_input_frame = CGRect::new(CGPoint::ZERO, CGSize::new(1.0, 1.0));
        let text_input_view = TextInputView::new(text_input_frame, main_thread);
        text_input_view.setAlpha(0.01);
        text_input_view.setUserInteractionEnabled(true);
        view.addSubview(&text_input_view);
        // Markie patch: iOS text selection (text_selection.rs).
        let text_interaction = text_selection::install(&view, &text_input_view, main_thread);
        text_selection::observe_loupe(&view, sel!(handleTextLoupe:));
        // On the text input view, so the menu's commands come from its
        // responder chain. Its frame starts at the Metal view's origin.
        let (edit_menu, edit_menu_delegate) = text_selection::install_edit_menu(&text_input_view, main_thread);

        // Markie patch: a window's minimum size bounds its scene's.
        let min_size = _params
            .window_min_size
            .map(|min| CGSize::new(f32::from(min.width) as f64, f32::from(min.height) as f64));
        if let (Some(scene), Some(min)) = (window_scene, min_size) {
            restrict_scene_size(scene, min);
        }

        let state = IosWindowState {
            platform: Rc::downgrade(platform),
            keyboard_observers: RefCell::default(),
            display_id: Cell::new(IosDisplay::from_screen(window.screen()).id()),
            display_changed_callback: CallbackSlot::default(),
            window,
            view_controller,
            view,
            text_input_view,
            scroll_recognizer,
            _pinch_recognizer: pinch_recognizer,
            pinch_scale: Cell::new(1.),
            back_recognizer,
            _text_interaction: text_interaction,
            edit_menu,
            _edit_menu_delegate: edit_menu_delegate,
            loupe: Cell::new(None),
            touch_start_text: RefCell::new(None),
            uikit_touch: Cell::new(None),
            gpui_touch_object: RefCell::new(None),
            released_tap: Cell::new(None),
            gpui_touch: Cell::new(None),
            last_gpui_tap: Cell::new(None),
            multi_tap: Cell::new(false),
            text_drag: Cell::new(None),
            watched_text_gestures: RefCell::default(),
            text_autoscrolling: Cell::new(false),
            bounds: Cell::new(screen_bounds),
            scale_factor: Cell::new(scale_factor),
            input_handler: CallbackSlot::default(),
            request_frame_callback: CallbackSlot::default(),
            force_next_frame: Cell::new(true),
            input_callback: CallbackSlot::default(),
            active_status_callback: CallbackSlot::default(),
            visibility: Cell::new(WindowVisibility::Visible),
            visibility_callback: CallbackSlot::default(),
            hover_status_callback: CallbackSlot::default(),
            resize_callback: CallbackSlot::default(),
            moved_callback: CallbackSlot::default(),
            should_close_callback: CallbackSlot::default(),
            hit_test_callback: CallbackSlot::default(),
            close_callback: CallbackSlot::default(),
            appearance_changed_callback: CallbackSlot::default(),
            insets_changed_callback: CallbackSlot::default(),
            keyboard_dismiss_touch: Cell::new(None),
            back_gesture_start: Cell::new(None),
            keyboard_height: Cell::new(0.),
            keyboard_frame: Cell::new(None),
            keyboard_overlap: Cell::new(0.),
            caret_reveal_passes: Cell::new(0),
            hold_tap: Cell::new(None),
            mouse_position: Cell::new(Point::default()),
            modifiers: Cell::new(Modifiers::default()),
            handle,
            held_modifiers: Cell::new(HeldModifiers::default()),
            capslock: Cell::new(false),
            presses: RefCell::default(),
            key_repeat: RefCell::default(),
            min_size,
            renderer: Mutex::new(renderer),
            drag_drop: RefCell::new(None),
            test_drag_source: RefCell::new(None),
            test_drop_target: RefCell::new(None),
        };

        Ok(Self {
            state: Rc::new(state),
        })
    }

    pub(crate) fn register(&self) {
        if let Some(platform) = self.platform.upgrade() {
            platform.application.register_window(&self.state);
        }

        let window = Rc::downgrade(&self.state);
        *self.view_controller.ivars().0.borrow_mut() = window.clone();
        *self.view.ivars().0.borrow_mut() = window.clone();
        self.text_input_view.set_window(window);

        self.state.register_keyboard_observers();
        // Markie patch: drops in, drags out.
        let drag_drop = super::drag_drop::install(&self.state, &self.view);
        self.state.drag_drop.replace(Some(drag_drop));
        self.state
            .test_drag_source
            .replace(super::test_drag_source::install_from_env(&self.view));
        self.state
            .test_drop_target
            .replace(super::test_drop_target::install_from_env(&self.view));
    }
}

impl IosWindowState {
    /// Markie patch: delivers an input event to GPUI, for drag and drop.
    /// None when GPUI is not listening (or is already dispatching).
    pub(super) fn dispatch_input(&self, input: PlatformInput) -> Option<DispatchEventResult> {
        self.input_callback.with(|callback| callback(input))
    }

    /// Markie patch: the view GPUI draws into, for drag and drop.
    pub(super) fn metal_view(&self) -> &UIView {
        &self.view
    }

    /// Markie patch: the executor for work that must return to the main thread.
    pub(super) fn foreground_executor(&self) -> Option<gpui::ForegroundExecutor> {
        self.platform
            .upgrade()
            .map(|platform| platform.foreground_executor())
    }

    #[allow(deprecated)] // `effectiveGeometry` needs iOS 16.
    pub(super) fn attach_to_scene(&self, scene: &UIWindowScene) {
        self.window.setWindowScene(Some(scene));
        // Markie patch: a window that waited for its scene takes its size.
        self.window.setFrame(scene.coordinateSpace().bounds());
        if let Some(min) = self.min_size {
            restrict_scene_size(scene, min);
        }
        self.window.makeKeyAndVisible();
        // Markie patch: hardware keys reach GPUI through the first responder.
        self.claim_keyboard_focus();
        self.handle_layout_change();
    }

    /// Markie patch: the scene the window is in, if any.
    pub(super) fn window_scene(&self) -> Option<Retained<UIWindowScene>> {
        self.window.windowScene()
    }

    /// Markie patch: the user closed this window's scene; GPUI closes the
    /// window.
    pub(super) fn scene_closed(&self) {
        self.window.setHidden(true);
        if let Some(callback) = self.close_callback.take() {
            callback();
        }
    }

    fn register_keyboard_observers(self: &Rc<Self>) {
        unsafe {
            let notification_center = NSNotificationCenter::defaultCenter();

            let window = Rc::downgrade(self);
            let frame_change_block =
                block2::RcBlock::new(move |notification: NonNull<NSNotification>| {
                    let Some(user_info) = notification.as_ref().userInfo() else {
                        return;
                    };
                    let Some(frame_value) = user_info.objectForKey(UIKeyboardFrameEndUserInfoKey)
                    else {
                        return;
                    };
                    let Some(frame_value) = frame_value.downcast_ref::<NSValue>() else {
                        return;
                    };
                    let frame = frame_value.CGRectValue();
                    if let Some(window) = window.upgrade() {
                        // Markie patch (lane K): the screen the keyboard is
                        // on (iOS 16 and later), so a window on another
                        // display leaves room for no keyboard.
                        let screen = notification.as_ref().object().and_then(|object| object.downcast::<UIScreen>().ok());
                        window.keyboard_changed(Some(frame), screen);
                    }
                });

            let window = Rc::downgrade(self);
            let hide_block = block2::RcBlock::new(move |_notification: NonNull<NSNotification>| {
                if let Some(window) = window.upgrade() {
                    window.keyboard_changed(None, None);
                }
            });

            let frame_observer = notification_center.addObserverForName_object_queue_usingBlock(
                Some(UIKeyboardWillChangeFrameNotification),
                None,
                None,
                &frame_change_block,
            );
            let hide_observer = notification_center.addObserverForName_object_queue_usingBlock(
                Some(UIKeyboardWillHideNotification),
                None,
                None,
                &hide_block,
            );
            self.keyboard_observers
                .borrow_mut()
                .extend([frame_observer, hide_observer]);
        }
    }

    /// Delivers a UIKit touch through GPUI's platform-neutral touch API.
    pub fn handle_touch(&self, touch: &UITouch, _event: Option<&UIEvent>) {
        // GPUI timestamps delivery itself. Replaying UIKit's historical coalesced
        // samples here would make them appear simultaneous and distort fling velocity.
        let id = touch_id(touch);
        // Markie patch (ENG-9513): this touch's end already went to GPUI
        // (`release_lifted_tap`). A touch that begins is a new one at the
        // same address, so it goes through.
        if self.released_tap.get() == Some(id) {
            match touch.phase() {
                objc2_ui_kit::UITouchPhase::Began => self.released_tap.set(None),
                objc2_ui_kit::UITouchPhase::Ended | objc2_ui_kit::UITouchPhase::Cancelled => {
                    self.released_tap.set(None);
                    return;
                }
                _ => return,
            }
        }
        self.handle_touch_sample(touch, id);
    }

    /// Markie patch (ENG-9513): hands GPUI the end of its tap before a typed
    /// key, if the finger has lifted but UIKit still holds the end back.
    /// UIKit's text gestures keep a lifted finger from the view while they
    /// may still recognize (`delaysTouchesEnded`), up to about 0.3 s, and
    /// GPUI makes its tap, and moves the caret, only on that end. A key typed
    /// in the wait went to the old caret: the first letter landed where the
    /// caret had been and the rest where the tap was. The hold itself stays,
    /// so a double tap still reaches GPUI as one burst and counts as one.
    pub(super) fn release_lifted_tap(&self) {
        let Some(touch) = self.gpui_touch_object.borrow().clone() else {
            return;
        };
        if touch.phase() != objc2_ui_kit::UITouchPhase::Ended {
            return;
        }
        let id = touch_id(&touch);
        super::trace::trace!("tap at {:?} released for a key", touch.locationInView(Some(&self.view)));
        self.handle_touch_sample(&touch, id);
        self.released_tap.set(Some(id));
    }

    fn handle_touch_sample(&self, touch: &UITouch, id: TouchId) {
        let position = touch_location_in_view(touch, &self.view);
        self.mouse_position.set(position);

        let event = TouchEvent {
            id,
            phase: touch_phase(touch),
            position,
            predicted_position: None,
            force: touch_force(touch),
        };
        self.handle_keyboard_dismiss_touch(&event);
        if event.phase == TouchPhase::Started {
            // Markie patch (lane G): a quick second or third tap in the same
            // place is GPUI's, which counts it into a double or triple tap,
            // even on the caret or the word the first tap selected.
            let multi_tap = self.last_gpui_tap.get().is_some_and(|(time, at)| {
                let delta = position - at;
                selection_support::continues_taps(
                    time.elapsed().as_secs_f64(),
                    f32::from(delta.x),
                    f32::from(delta.y),
                )
            });
            self.multi_tap.set(multi_tap);
            // Markie patch: see `touch_start_text` and `uikit_touch`.
            let hit = self
                .with_input_handler(|handler| text_selection::hit_test(handler, position))
                .flatten();
            if !multi_tap && hit.as_ref().is_some_and(|hit| {
                hit.on_selection || (hit.selection.is_empty() && text_selection::tap_is_for_uikit(hit, position))
            }) {
                self.uikit_touch.set(Some(id));
            }
            *self.touch_start_text.borrow_mut() = hit;
        }
        if self.uikit_touch.get() == Some(id) {
            // UIKit adjusts the selection or shows its menu; a GPUI pan would
            // scroll the text out from under it.
            if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                self.uikit_touch.set(None);
            }
            return;
        }
        self.track_gpui_tap(id, &event);
        match event.phase {
            TouchPhase::Started => {
                *self.gpui_touch_object.borrow_mut() = Some(objc2::Message::retain(touch));
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.gpui_touch_object.borrow_mut().take();
            }
            _ => {}
        }
        let holds = self.text_input_view.keyboard_hold_count();
        self.input_callback
            .with(|callback| callback(PlatformInput::Touch(event)));
        self.release_hold_after_tap(holds);
    }

    /// Markie patch (lane K): after GPUI has handled a tap, a keyboard held
    /// for the focused text comes up if the tap was in that text: the caret
    /// is now within a line of the tap. Where the touch started is not
    /// enough: a scrolled editor's element can be its first screen of content.
    /// A tap whose own handling started a hold (`holds` is the count from
    /// before it) leaves that hold alone: a tap that opens a document, or
    /// switches its mode, keeps the keyboard down for the new editor.
    fn release_hold_after_tap(&self, holds: u64) {
        let Some(position) = self.hold_tap.take() else { return };
        if self.text_input_view.keyboard_hold_count() != holds {
            super::trace::trace!("tap at {position:?} started a keyboard hold; kept");
            return;
        }
        let started_in_text = self.touch_start_text.borrow().is_some();
        let in_text = self
            .with_input_handler(|handler| text_selection::caret_near_tap(handler, position))
            .flatten()
            .unwrap_or(started_in_text);
        if self.text_input_view.keyboard_hold_tapped(in_text) {
            self.show_keyboard();
        }
    }

    /// Markie patch (lane G): remembers where GPUI's last tap ended, for
    /// `continues_taps`, and shows the edit menu once a double or triple tap
    /// has selected text, as iOS does.
    fn track_gpui_tap(&self, id: TouchId, event: &TouchEvent) {
        match event.phase {
            TouchPhase::Started => {
                self.gpui_touch.set(Some((id, std::time::Instant::now(), event.position)));
            }
            TouchPhase::Ended => {
                let tap = self.gpui_touch.take().is_some_and(|(touch, began, at)| {
                    let delta = event.position - at;
                    touch == id
                        && began.elapsed().as_secs_f64() < 0.5
                        && f32::from(delta.x).hypot(f32::from(delta.y)) <= selection_support::MULTI_TAP_SLOP
                });
                self.last_gpui_tap
                    .set(tap.then(|| (std::time::Instant::now(), event.position)));
                // Markie patch (lane K): once GPUI has the tap,
                // `release_hold_after_tap` looks where it put the caret.
                if tap {
                    self.hold_tap.set(Some(event.position));
                }
                if tap && self.multi_tap.get() {
                    unsafe {
                        let view: &objc2_foundation::NSObject = &self.view;
                        objc2_foundation::NSObjectNSDelayedPerforming::performSelector_withObject_afterDelay(
                            view,
                            sel!(presentTextEditMenuIfSelected),
                            None,
                            0.15,
                        );
                    }
                }
            }
            TouchPhase::Cancelled => {
                self.gpui_touch.set(None);
                self.last_gpui_tap.set(None);
            }
            _ => {}
        }
    }

    fn press_is_in_selection_body(&self, position: Point<Pixels>) -> bool {
        let Some((range, start, end)) = self.text_input_view.selection_ends() else {
            return false;
        };
        let rect = |bounds: Bounds<Pixels>| {
            (
                f32::from(bounds.origin.x),
                f32::from(bounds.origin.y),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
            )
        };
        !range.is_empty()
            && selection_support::in_selection_body(
                f32::from(position.x),
                f32::from(position.y),
                rect(start),
                rect(end),
            )
    }

    fn present_text_edit_menu_if_selected(&self) {
        if self
            .text_input_view
            .selection_ends()
            .is_some_and(|(range, _, _)| !range.is_empty())
        {
            self.present_text_edit_menu();
        }
    }

    /// Delivers one step of a trackpad or mouse-wheel scroll gesture.
    fn handle_scroll(&self, recognizer: &UIPanGestureRecognizer) {
        let Some(event) = scroll_event(recognizer, &self.view) else {
            return;
        };
        self.mouse_position.set(event.position);
        self.modifiers.set(event.modifiers);
        self.input_callback
            .with(|callback| callback(PlatformInput::Scroll(event)));
    }

    /// Markie patch (lane H): delivers one step of a two-finger pinch.
    fn handle_pinch(&self, recognizer: &UIPinchGestureRecognizer) {
        let Some(event) = pinch_event(recognizer, &self.view, &self.pinch_scale) else {
            return;
        };
        super::trace::trace!("pinch {:?} delta {}", event.phase, event.delta);
        self.input_callback
            .with(|callback| callback(PlatformInput::Pinch(event)));
    }

    /// Markie patch: whether a recognizer on the Metal view may begin.
    fn gesture_should_begin(&self, recognizer: &UIGestureRecognizer) -> bool {
        let is = |other: &UIGestureRecognizer| std::ptr::eq(recognizer, other);
        if is(&self.back_recognizer) {
            return self.begin_back_gesture(recognizer);
        }
        if is(&self.scroll_recognizer) {
            return true;
        }
        if text_selection::is_text_gesture(recognizer) {
            return self.text_gesture_should_begin(recognizer);
        }
        super::trace::trace!(
            "gesture {:?} {} begins",
            recognizer.name().map(|name| name.to_string()),
            recognizer.class().name().to_string_lossy()
        );
        true
    }

    /// Markie patch: lets one of UIKit's text gestures begin only where it
    /// does not take a tap or a pan from GPUI. See text_selection.rs.
    fn text_gesture_should_begin(&self, recognizer: &UIGestureRecognizer) -> bool {
        let location = recognizer.locationInView(Some(&self.view));
        let position = Point::new(px(location.x as f32), px(location.y as f32));
        let gesture = text_selection::classify(recognizer);
        let Some(hit) = self
            .with_input_handler(|handler| text_selection::hit_test(handler, position))
            .flatten()
        else {
            log::debug!("text gesture {gesture:?} refused: no focused input under the finger");
            return false;
        };
        // Markie patch (lane G): a press in the body of the selection, clear
        // of its handles, lifts the text for a drag out (drag_drop.rs). UIKit's
        // loupe and range adjustment would otherwise take it and move an end.
        if hit.on_selection
            && matches!(gesture, TextGesture::Select | TextGesture::Other)
            && self.press_is_in_selection_body(position)
        {
            super::trace::trace!(
                "text gesture {:?} at {position:?} left to the drag: in the selection body",
                recognizer.name().map(|name| name.to_string())
            );
            return false;
        }
        let allowed = match gesture {
            // Markie patch (lane G): the next tap of a double or triple tap.
            TextGesture::Tap if self.multi_tap.get() => false,
            TextGesture::Tap => {
                let start = self.touch_start_text.borrow().clone();
                let start = start.as_ref().unwrap_or(&hit);
                let for_uikit = text_selection::tap_is_for_uikit(start, position);
                if for_uikit && start.selection.is_empty() {
                    // A tap on the caret shows the edit menu, with Paste.
                    self.present_text_edit_menu_later();
                }
                for_uikit
            }
            TextGesture::Select => {
                if hit.offset.is_none() && !hit.on_selection {
                    // An editor that exposes only its focused paragraph to the
                    // input system: a tap moves its caret to the pressed one,
                    // which then answers UIKit's queries. A press on a handle
                    // keeps the selection where it is.
                    for event in text_selection::tap_events(position) {
                        self.input_callback.with(|callback| callback(event));
                    }
                }
                true
            }
            TextGesture::Other => true,
        };
        if allowed {
            // UIKit only shows a selection while its text input is first
            // responder. Markie patch (lane K): which ends a keyboard hold.
            self.show_keyboard();
            self.text_input_view.reconcile_now();
            // Markie patch (lane G): follow a handle or loupe drag, to
            // scroll the text when it reaches an edge.
            if text_selection::drags_text(recognizer) {
                self.watch_text_drag(recognizer);
            }
        }
        super::trace::trace!(
            "text gesture {:?} {:?} at {position:?}: {allowed}",
            recognizer.name().map(|name| name.to_string()),
            gesture
        );
        allowed
    }

    /// Markie patch (lane G): adds `handleTextDrag:` to a recognizer once.
    fn watch_text_drag(&self, recognizer: &UIGestureRecognizer) {
        let key = recognizer as *const UIGestureRecognizer as usize;
        let mut watched = self.watched_text_gestures.borrow_mut();
        if watched.contains(&key) {
            return;
        }
        watched.push(key);
        // SAFETY: the Metal view implements the action and outlives its
        // recognizers.
        unsafe { recognizer.addTarget_action(&*self.view, sel!(handleTextDrag:)) };
        // A recognizer already past `Began` would miss it otherwise.
        self.handle_text_drag(recognizer);
    }

    /// Markie patch (lane G, ENG-9434): tracks a handle or loupe drag. UIKit
    /// scrolls a selection drag only inside a `UIScrollView`; GPUI scrolls
    /// itself, so near the top or bottom of the text this scrolls it and
    /// moves the dragged end with it (`text_autoscroll_tick`).
    fn handle_text_drag(&self, recognizer: &UIGestureRecognizer) {
        use objc2_ui_kit::UIGestureRecognizerState as State;
        let location = recognizer.locationInView(Some(&self.view));
        let position = Point::new(px(location.x as f32), px(location.y as f32));
        match recognizer.state() {
            State::Began => {
                let anchor = self.text_input_view.selection_ends().and_then(|(range, start, end)| {
                    if range.is_empty() {
                        return None;
                    }
                    let centre = |bounds: Bounds<Pixels>| {
                        let c = bounds.center();
                        (f32::from(c.x), f32::from(c.y))
                    };
                    let moves_end = selection_support::drags_end(
                        f32::from(position.x),
                        f32::from(position.y),
                        centre(start),
                        centre(end),
                    );
                    Some(if moves_end { range.start } else { range.end })
                });
                super::trace::trace!("text drag began at {position:?}, anchor {anchor:?}");
                self.text_drag.set(Some(TextDrag { position, began: position, anchor }));
                self.start_text_autoscroll();
            }
            State::Changed => {
                if let Some(drag) = self.text_drag.get() {
                    self.text_drag.set(Some(TextDrag { position, ..drag }));
                    self.start_text_autoscroll();
                }
            }
            State::Possible => {}
            _ => {
                if self.text_drag.take().is_some() {
                    super::trace::trace!("text drag ended at {position:?}");
                }
            }
        }
    }

    fn start_text_autoscroll(&self) {
        if self.text_autoscrolling.replace(true) {
            return;
        }
        unsafe {
            let view: &objc2_foundation::NSObject = &self.view;
            objc2_foundation::NSObjectNSDelayedPerforming::performSelector_withObject_afterDelay(
                view,
                sel!(textAutoscrollTick),
                None,
                TEXT_AUTOSCROLL_INTERVAL,
            );
        }
    }

    /// One autoscroll step: first the dragged end follows the text the last
    /// step scrolled under the finger, then the text scrolls again.
    fn text_autoscroll_tick(&self) {
        self.text_autoscrolling.set(false);
        let Some(drag) = self.text_drag.get() else { return };
        let Some(element) = self.text_input_view.element_bounds() else { return };
        let window = self.bounds.get();
        // The visible text: the window above the keyboard. An editor's
        // element can be its scrolled content (Markie's rich editor), so it
        // only lowers the top edge when it starts inside the window.
        let top = if element.top() >= window.top() { element.top() } else { window.top() };
        let bottom = window.bottom() - px(self.keyboard_overlap.get());
        let step = selection_support::autoscroll_step(
            f32::from(drag.position.y),
            f32::from(drag.began.y),
            f32::from(top),
            f32::from(bottom),
        );
        if step == 0. {
            return;
        }
        // The finger may be past the edge: take the text at the edge.
        let inside = Point::new(
            drag.position
                .x
                .clamp(element.left() + px(1.), (element.right() - px(1.)).max(element.left())),
            drag.position.y.clamp(top + px(1.), (bottom - px(1.)).max(top)),
        );
        if let Some(offset) = self.text_input_view.offset_at(inside) {
            let range = match drag.anchor {
                Some(anchor) => anchor.min(offset)..anchor.max(offset),
                None => offset..offset,
            };
            self.text_input_view.select_natively(range);
        }
        super::trace::trace!("text autoscroll {step} at {inside:?}, text from {top:?} to {bottom:?}");
        self.input_callback.with(|callback| {
            callback(PlatformInput::Scroll(ScrollEvent {
                position: inside,
                delta: ScrollDelta::Pixels(Point::new(px(0.), px(step))),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            }))
        });
        self.start_text_autoscroll();
    }

    /// Markie patch: in editable text, UIKit's long press is a loupe that
    /// moves the caret. A press that ends where it started selects the word
    /// under the caret and shows the edit menu, as the iPad spec asks.
    fn handle_text_loupe(&self, recognizer: &UIGestureRecognizer) {
        use objc2_ui_kit::UIGestureRecognizerState as State;
        let location = recognizer.locationInView(Some(&self.view));
        let position = Point::new(px(location.x as f32), px(location.y as f32));
        match recognizer.state() {
            State::Began => self.loupe.set(Some((position, false))),
            State::Changed => {
                if let Some((start, moved)) = self.loupe.get() {
                    let delta = position - start;
                    let far = delta.x.abs() > text_selection::LOUPE_SLOP
                        || delta.y.abs() > text_selection::LOUPE_SLOP;
                    self.loupe.set(Some((start, moved || far)));
                }
            }
            State::Ended => {
                if let Some((_, false)) = self.loupe.take() {
                    if self.text_input_view.select_word_at_caret() {
                        self.loupe.set(None);
                        self.present_text_edit_menu_later();
                    }
                }
            }
            _ => self.loupe.set(None),
        }
    }

    pub(super) fn present_text_edit_menu_later(&self) {
        // After the deferred reconciliation has told UIKit the new selection.
        unsafe {
            let view: &objc2_foundation::NSObject = &self.view;
            objc2_foundation::NSObjectNSDelayedPerforming::performSelector_withObject_afterDelay(
                view,
                sel!(presentTextEditMenu),
                None,
                0.05,
            );
        }
    }

    fn present_text_edit_menu(&self) {
        let Some(rect) = self.text_input_view.selection_first_rect() else {
            return;
        };
        text_selection::present_edit_menu(&self.edit_menu, rect);
    }

    /// Markie patch: runs an edit menu command as the keystroke the focused
    /// view binds it to.
    pub(super) fn perform_edit_command(&self, command: EditCommand) {
        for (down, up) in command.events() {
            let handled = text_selection::handled(
                self.input_callback.with(|callback| callback(down)),
            );
            self.input_callback.with(|callback| callback(up));
            if handled {
                // The action changed the text or selection behind UIKit's back.
                self.text_input_view.note_edit();
                return;
            }
        }
        log::warn!("edit menu {command:?}: no binding in the focused view");
    }

    /// Offers a starting back gesture to GPUI, returning whether an element
    /// claimed it.
    fn begin_back_gesture(&self, recognizer: &UIGestureRecognizer) -> bool {
        let location = recognizer.locationInView(Some(&self.view));
        let start_position = Point::new(px(location.x as f32), px(location.y as f32));
        let claimed = self
            .input_callback
            .with(|callback| {
                callback(PlatformInput::BackGesture(BackGestureEvent {
                    phase: BackGesturePhase::Started,
                    start_position,
                    progress: 0.,
                }))
            })
            .is_some_and(|result| result.default_prevented);
        self.back_gesture_start
            .set(claimed.then_some(start_position));
        claimed
    }

    /// Delivers a step of a claimed back gesture.
    fn handle_back_gesture(&self, recognizer: &UIScreenEdgePanGestureRecognizer) {
        let Some(start_position) = self.back_gesture_start.get() else {
            return;
        };
        let Some(event) = back_event(recognizer, &self.view, start_position) else {
            return;
        };
        if matches!(
            event.phase,
            BackGesturePhase::Committed | BackGesturePhase::Cancelled
        ) {
            self.back_gesture_start.set(None);
        }
        self.input_callback
            .with(|callback| callback(PlatformInput::BackGesture(event)));
    }

    fn handle_keyboard_dismiss_touch(&self, event: &TouchEvent) {
        if self.keyboard_height.get() <= 0. {
            self.keyboard_dismiss_touch.set(None);
            return;
        }

        match event.phase {
            TouchPhase::Started if self.keyboard_dismiss_touch.get().is_none() => {
                self.keyboard_dismiss_touch.set(Some(KeyboardDismissTouch {
                    id: event.id,
                    start_position: event.position,
                }));
            }
            TouchPhase::Moved => {
                let Some(touch) = self
                    .keyboard_dismiss_touch
                    .get()
                    .filter(|touch| touch.id == event.id)
                else {
                    return;
                };
                let delta = event.position - touch.start_position;
                if delta.y >= KEYBOARD_DISMISS_DISTANCE && delta.y.abs() > delta.x.abs() * 1.25 {
                    self.keyboard_dismiss_touch.set(None);
                    self.hide_keyboard();
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                if self
                    .keyboard_dismiss_touch
                    .get()
                    .is_some_and(|touch| touch.id == event.id)
                {
                    self.keyboard_dismiss_touch.set(None);
                }
            }
            TouchPhase::Started => {}
        }
    }

    // Markie patch: hardware keys. UIKit delivers a hardware key to the first
    // responder as a press. GPUI sees it first; only what GPUI leaves goes
    // on to UIKit, so the text system inserts unhandled typing exactly once,
    // the way the Mac backend falls back to `interpretKeyEvents`.

    /// A key went down. Returns whether UIKit should also get the press.
    pub(super) fn press_began(
        self: &Rc<Self>,
        code: isize,
        characters: &str,
        characters_ignoring_modifiers: &str,
        flags: UIKeyModifierFlags,
    ) -> bool {
        super::trace::trace!("press began {code} {characters:?}");
        self.stop_key_repeat();
        self.update_capslock(flags);
        let mut held = self.held_modifiers.get();
        let changed = held.update(code, true);
        self.held_modifiers.set(held);
        if let Some(modifiers) = changed {
            self.dispatch_modifiers(modifiers);
        }
        let modifiers = key_modifiers(flags);
        let Some(keystroke) =
            keys::keystroke(code, characters, characters_ignoring_modifiers, modifiers)
        else {
            self.presses
                .borrow_mut()
                .insert(code, (PressRoute::System, None));
            return true;
        };
        // An input method composing marked text gets every key first.
        let composing = self
            .with_input_handler(|handler| handler.marked_text_range())
            .flatten()
            .is_some();
        if composing {
            self.presses
                .borrow_mut()
                .insert(code, (PressRoute::System, Some(keystroke)));
            return true;
        }
        let event = KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        };
        let handled = self.dispatch_key_down(event.clone());
        super::trace::trace!("key down {:?} handled {handled}", event.keystroke);
        let route = keys::route_key_after_dispatch(&keystroke.key, handled);
        // Markie patch (lane K): a character typed on a hardware keyboard
        // while the on-screen keyboard is held down for the focused text (a
        // keyboard connected after the document opened). The Metal view has
        // the press and cannot insert it: the text takes it, and the hold
        // ends, so the text input view takes the keys from now on. The same
        // for a key whose press let the keyboard up (a tap released for it,
        // `release_lifted_tap`): the text input view takes the keys only
        // from the next turn of the run loop.
        if route == PressRoute::System
            && (self.text_input_view.keyboard_held_for_field()
                || self.text_input_view.keyboard_coming_for_field())
            && let Some(text) = keyboard_support::typed_text(
                keystroke.key_char.as_deref(),
                keystroke.modifiers.platform || keystroke.modifiers.control || keystroke.modifiers.function,
            )
        {
            super::trace::trace!("typed {text:?} while the keyboard was held");
            self.show_keyboard();
            self.with_input_handler(|handler| handler.replace_text_in_range(None, text));
            self.presses
                .borrow_mut()
                .insert(code, (PressRoute::Gpui, Some(keystroke)));
            return false;
        }
        self.presses
            .borrow_mut()
            .insert(code, (route, Some(keystroke)));
        if route == PressRoute::Gpui {
            self.start_key_repeat(code, event);
        }
        route == PressRoute::System
    }

    /// A key came up or UIKit cancelled it. Returns whether UIKit should
    /// also get the press, which it does when it had the key-down.
    pub(super) fn press_ended(&self, code: isize, flags: UIKeyModifierFlags) -> bool {
        if self
            .key_repeat
            .borrow()
            .as_ref()
            .is_some_and(|(repeating, _)| *repeating == code)
        {
            self.stop_key_repeat();
        }
        self.update_capslock(flags);
        let mut held = self.held_modifiers.get();
        let changed = held.update(code, false);
        self.held_modifiers.set(held);
        if let Some(modifiers) = changed {
            self.dispatch_modifiers(modifiers);
        }
        let (route, keystroke) = self
            .presses
            .borrow_mut()
            .remove(&code)
            .unwrap_or((PressRoute::System, None));
        if let Some(keystroke) = keystroke {
            self.input_callback.with(|callback| {
                callback(PlatformInput::KeyUp(KeyUpEvent { keystroke }))
            });
        }
        route == PressRoute::System
    }

    /// Forgets held keys when the window stops getting them, so no key
    /// repeats and no modifier stays stuck.
    pub(super) fn release_keys(&self) {
        self.stop_key_repeat();
        self.presses.borrow_mut().clear();
        let mut held = self.held_modifiers.get();
        let changed = held.clear();
        self.held_modifiers.set(held);
        if let Some(modifiers) = changed {
            self.dispatch_modifiers(modifiers);
        }
    }

    /// Markie patch (lane H, ENG-9447): the on-screen keyboard's Return,
    /// Tab and Delete arrive as text edits, never as presses. GPUI gets each
    /// as its key first, as a hardware key and the Mac's do, so a field's
    /// Enter, the editors' Enter, Tab and Backspace bindings (list markup,
    /// indenting, a CSV cell move) see it. Returns whether GPUI handled it.
    pub(super) fn type_key(&self, key: &str) -> bool {
        let keystroke = Keystroke {
            modifiers: Modifiers::default(),
            key: key.into(),
            key_char: keys::key_char(key).map(str::to_string),
        };
        let handled = self.dispatch_key_down(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        super::trace::trace!("on-screen {key} handled {handled}");
        self.input_callback
            .with(|callback| callback(PlatformInput::KeyUp(KeyUpEvent { keystroke })));
        // The key changed the text or selection behind UIKit's back.
        self.text_input_view.note_edit();
        handled
    }

    /// Whether UIKit holds a hardware press of this key that GPUI left to
    /// it: its text edit is that press's, which GPUI has already seen.
    pub(super) fn system_holds_key(&self, key: &str) -> bool {
        self.presses.borrow().values().any(|(route, keystroke)| {
            *route == PressRoute::System && keystroke.as_ref().is_some_and(|k| k.key == key)
        })
    }

    /// Sends a key-down to GPUI. Returns whether GPUI handled it.
    pub(super) fn dispatch_key_down(&self, event: KeyDownEvent) -> bool {
        self.input_callback
            .with(|callback| !callback(PlatformInput::KeyDown(event)).propagate)
            .unwrap_or(false)
    }

    fn dispatch_modifiers(&self, modifiers: Modifiers) {
        self.modifiers.set(modifiers);
        let capslock = Capslock {
            on: self.capslock.get(),
        };
        self.input_callback.with(|callback| {
            callback(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                modifiers,
                capslock,
            }))
        });
    }

    fn update_capslock(&self, flags: UIKeyModifierFlags) {
        self.capslock
            .set(flags.contains(UIKeyModifierFlags::AlphaShift));
    }

    /// Repeats a key GPUI handled while it stays down, as AppKit does for
    /// the Mac backend. A repeat GPUI no longer handles ends the repeat.
    fn start_key_repeat(self: &Rc<Self>, code: isize, event: KeyDownEvent) {
        let Some(platform) = self.platform.upgrade() else {
            return;
        };
        let timers = platform.background_executor.clone();
        let window = Rc::downgrade(self);
        let task = platform.foreground_executor.spawn(async move {
            timers.timer(keys::KEY_REPEAT_DELAY).await;
            loop {
                let Some(window) = window.upgrade() else {
                    return;
                };
                let handled = window.dispatch_key_down(KeyDownEvent {
                    is_held: true,
                    ..event.clone()
                });
                drop(window);
                if !handled {
                    return;
                }
                timers.timer(keys::KEY_REPEAT_INTERVAL).await;
            }
        });
        *self.key_repeat.borrow_mut() = Some((code, task));
    }

    fn stop_key_repeat(&self) {
        let repeat = self.key_repeat.borrow_mut().take();
        drop(repeat);
    }

    pub(super) fn request_frame(&self) {
        self.request_frame_callback.with(|callback| {
            let force_render = self.force_next_frame.replace(false);
            callback(RequestFrameOptions {
                force_render,
                ..Default::default()
            });
        });
    }

    /// Query the safe area insets from the UIView.
    ///
    /// Returns `(top, bottom, left, right)` in logical points.
    /// These represent the areas occupied by system UI (status bar,
    /// home indicator, camera notch) that content should avoid.
    fn safe_area_insets(&self) -> (f32, f32, f32, f32) {
        let insets = self.view.safeAreaInsets();
        (
            insets.top as f32,
            insets.bottom as f32,
            insets.left as f32,
            insets.right as f32,
        )
    }

    fn current_insets(&self) -> WindowInsets {
        let (top, bottom, left, right) = self.safe_area_insets();
        WindowInsets {
            safe_area: Edges {
                top: px(top),
                right: px(right),
                bottom: px(bottom),
                left: px(left),
            },
            ime: Edges {
                // Markie patch (lane K): the part of a docked keyboard over
                // this window, not the keyboard's whole height.
                bottom: px(self.keyboard_overlap.get()),
                ..Default::default()
            },
            corner_radii: self.display_corner_radii(),
        }
    }

    fn display_corner_radii(&self) -> Corners<Pixels> {
        if !reports_corner_radii(&self.view) {
            return Corners::default();
        }
        let radius = |corner| px(self.view.effectiveRadiusForCorner(corner) as f32);
        Corners {
            top_left: radius(UIRectCorner::TopLeft),
            top_right: radius(UIRectCorner::TopRight),
            bottom_right: radius(UIRectCorner::BottomRight),
            bottom_left: radius(UIRectCorner::BottomLeft),
        }
    }

    fn notify_insets_changed(&self) {
        self.insets_changed_callback
            .with(|callback| callback(self.current_insets()));
    }

    fn notify_appearance_changed(&self) {
        self.appearance_changed_callback.with(|callback| callback());
    }

    /// Markie patch (lane K): the keyboard's end frame from a frame-change
    /// notification (None when it hides), and the screen it is on.
    /// `keyboard_height` keeps the whole keyboard's height for the dismiss
    /// drag; the insets take only a docked keyboard's part over this window.
    fn keyboard_changed(&self, frame: Option<CGRect>, screen: Option<Retained<UIScreen>>) {
        let height = frame.map_or(0., |frame| frame.size.height as f32).max(0.);
        if (self.keyboard_height.get() - height).abs() > 0.5 {
            self.keyboard_height.set(height);
            if height <= 0. {
                self.keyboard_dismiss_touch.set(None);
            }
        }
        let own_screen = self.window.screen();
        let on_this_screen = screen.is_none_or(|screen| std::ptr::eq(&*screen, &*own_screen));
        let docked = frame.filter(|frame| {
            on_this_screen && keyboard_support::is_docked(support_rect(*frame), support_rect(own_screen.bounds()))
        });
        self.keyboard_frame.set(docked);
        super::trace::trace!("keyboard frame {frame:?}, docked {}", docked.is_some());
        if self.update_keyboard_overlap() {
            self.notify_insets_changed();
        }
    }

    /// Markie patch (lane K): measures the docked keyboard against the view
    /// as it is laid out now (after a rotation or a Stage Manager resize too).
    /// Returns whether the overlap changed.
    fn update_keyboard_overlap(&self) -> bool {
        let overlap = match self.keyboard_frame.get() {
            Some(frame) => {
                let screen = self.window.screen();
                let in_view = self.view.convertRect_fromCoordinateSpace(frame, &screen.coordinateSpace());
                let bounds = self.view.bounds();
                keyboard_support::covered_height(
                    support_rect(in_view),
                    bounds.size.width as f32,
                    bounds.size.height as f32,
                )
            }
            None => 0.,
        };
        let old = self.keyboard_overlap.replace(overlap);
        if (old - overlap).abs() <= 0.5 {
            return false;
        }
        super::trace::trace!("keyboard overlap {old} -> {overlap}");
        if overlap <= 0. {
            self.caret_reveal_passes.set(0);
        } else if overlap > old {
            self.caret_reveal_passes.set(CARET_REVEAL_PASSES);
        }
        true
    }

    /// Markie patch (lane K): asks for the caret reveal after the frame being
    /// drawn, the first one laid out above the keyboard.
    fn schedule_caret_reveal(&self) {
        if self.keyboard_overlap.get() <= 0. {
            self.caret_reveal_passes.set(0);
            return;
        }
        // With the trace on, every frame's caret is checked against the
        // keyboard, for the UI tests; nothing scrolls unless a reveal is owed.
        if self.caret_reveal_passes.get() == 0 && !super::trace::enabled() {
            return;
        }
        // Each frame while it is owed asks again; the first run clears it.
        unsafe {
            let view: &objc2_foundation::NSObject = &self.view;
            objc2_foundation::NSObjectNSDelayedPerforming::performSelector_withObject_afterDelay(
                view,
                sel!(revealCaretAboveKeyboard),
                None,
                0.0,
            );
        }
    }

    /// Markie patch (lane K): the keyboard came up over the focused text. Its
    /// window is now laid out above the keyboard; if the caret ended up below
    /// the visible text, scroll the text under it up, the way a UITextView
    /// keeps its caret above the keyboard. Typing from then on keeps the
    /// caret in the editor's own (now shorter) view.
    fn reveal_caret_above_keyboard(&self) {
        let passes = self.caret_reveal_passes.replace(0);
        if passes == 0 && !super::trace::enabled() {
            return;
        }
        let overlap = self.keyboard_overlap.get();
        let Some(element) = self.text_input_view.element_bounds() else { return };
        let Some((_, _, caret)) = self.text_input_view.selection_ends() else { return };
        let window = self.bounds.get();
        let visible_bottom = window.bottom() - px(overlap);
        // An editor's element can be its scrolled content (Markie's rich
        // editor), so it only lowers the top edge when it starts inside.
        let visible_top = element.top().max(window.top());
        // The element's bottom is no limit: a scrolled editor's element
        // moves with its scroll.
        let delta = keyboard_support::reveal_delta(
            f32::from(caret.top()),
            f32::from(caret.bottom()),
            f32::from(visible_top),
            f32::from(visible_bottom),
        );
        super::trace::trace!(
            "caret check: caret {}..{}, text {}..{}, keyboard {overlap}, owed {passes}, scroll {delta}",
            f32::from(caret.top()),
            f32::from(caret.bottom()),
            f32::from(visible_top),
            f32::from(visible_bottom),
        );
        if passes == 0 || delta == 0. {
            return;
        }
        // Look again after the scroll: an editor can stop short of it.
        self.caret_reveal_passes.set(passes - 1);
        // Scroll over the visible text, where the editor's scroll area is,
        // not over the caret under the keyboard: the middle of it, or inside
        // a short element (a field) that ends above the keyboard.
        let bottom = if element.bottom() > visible_top { visible_bottom.min(element.bottom()) } else { visible_bottom };
        let position = Point::new(
            caret.left().clamp(element.left() + px(1.), (element.right() - px(1.)).max(element.left())),
            visible_top + (bottom - visible_top) / 2.,
        );
        self.input_callback.with(|callback| {
            callback(PlatformInput::Scroll(ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(Point::new(px(0.), px(delta))),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            }))
        });
        self.request_frame();
    }

    /// Markie patch: whether this window is the key window, in the scene in front.
    pub(super) fn is_key_window(&self) -> bool {
        self.window.isKeyWindow()
    }

    /// Markie patch: makes the Metal view the first responder unless the
    /// text input view is.
    pub(super) fn claim_keyboard_focus(&self) {
        if !self.text_input_view.isFirstResponder() && !self.view.isFirstResponder() {
            self.view.becomeFirstResponder();
        }
    }

    pub fn show_keyboard(&self) {
        // Markie patch (lane K): showing it ends a hold.
        self.text_input_view.end_keyboard_hold();
        self.text_input_view.set_keyboard_visible(true);
    }

    /// Markie patch (lane K): the keyboard stays down for the focused field
    /// until a tap in its text (`KeyboardHold`), not until the next frame.
    pub fn hide_keyboard(&self) {
        self.text_input_view.hold_keyboard();
    }

    pub(super) fn with_input_handler<R>(
        &self,
        callback: impl FnOnce(&mut PlatformInputHandler) -> R,
    ) -> Option<R> {
        self.input_handler.with(callback)
    }

    /// Notify the window when its UIKit scene becomes active or inactive.
    pub fn notify_active_status_change(&self, is_active: bool) {
        log::info!("GPUI iOS: Window active status changed to: {}", is_active);
        // Markie patch: no key stays held across losing the keyboard.
        if !is_active {
            self.release_keys();
        }

        self.active_status_callback
            .with(|callback| callback(is_active));
    }

    pub(crate) fn notify_visibility_change(&self, visibility: WindowVisibility) {
        if self.visibility.replace(visibility) != visibility {
            self.visibility_callback
                .with(|callback| callback(visibility));
        }
    }

    pub fn handle_layout_change(&self) {
        let view_bounds = self.view.bounds();
        let display = IosDisplay::from_screen(self.window.screen());
        if self.display_id.replace(display.id()) != display.id() {
            self.display_changed_callback.with(|callback| callback());
        }
        let scale = display.scale() as f64;

        let width = view_bounds.size.width as f32;
        let height = view_bounds.size.height as f32;
        let new_scale = scale as f32;

        let old_bounds = self.bounds.get();
        let old_scale = self.scale_factor.get();

        let new_size = size(px(width), px(height));
        // Markie patch (lane K): rotation and Stage Manager move the keyboard
        // against the view.
        self.update_keyboard_overlap();
        self.notify_insets_changed();

        if old_bounds.size == new_size && (old_scale - new_scale).abs() < 0.01 {
            return;
        }

        log::info!(
            "GPUI iOS: Layout changed — {:?} @{:.1}x → {:?} @{:.1}x",
            old_bounds.size,
            old_scale,
            new_size,
            new_scale,
        );

        // Update stored bounds (in logical pixels, matching GPUI convention).
        let new_bounds = Bounds {
            origin: Default::default(),
            size: new_size,
        };
        self.bounds.set(new_bounds);
        self.scale_factor.set(new_scale);
        // Update the Metal layer's contentsScale so the drawable has the
        // correct pixel dimensions.
        self.view.layer().setContentsScale(scale);

        let pixel_width = (width * new_scale) as i32;
        let pixel_height = (height * new_scale) as i32;
        self.renderer
            .lock()
            .update_drawable_size(size(DevicePixels(pixel_width), DevicePixels(pixel_height)));

        self.resize_callback
            .with(|callback| callback(new_size, new_scale));
    }
}

/// Markie patch: the modifiers a key press carries.
fn key_modifiers(flags: UIKeyModifierFlags) -> Modifiers {
    Modifiers {
        control: flags.contains(UIKeyModifierFlags::Control),
        alt: flags.contains(UIKeyModifierFlags::Alternate),
        shift: flags.contains(UIKeyModifierFlags::Shift),
        platform: flags.contains(UIKeyModifierFlags::Command),
        function: false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PressPhase {
    Began,
    Ended,
}

/// Markie patch: offers each hardware key press in `presses` to the window,
/// and returns the presses UIKit should still get, if any.
pub(super) fn presses_for_uikit(
    window: &WindowReference,
    presses: &NSSet<UIPress>,
    phase: PressPhase,
) -> Option<Retained<NSSet<UIPress>>> {
    let window = window.0.borrow().upgrade();
    let main_thread = main_thread_marker()?;
    if let (Some(window), PressPhase::Began) = (&window, &phase) {
        window.release_lifted_tap();
    }
    let mut passed = Vec::new();
    for press in presses.iter() {
        let pass = match (&window, press.key(main_thread)) {
            (Some(window), Some(key)) => {
                let code = key.keyCode().0 as isize;
                let flags = key.modifierFlags();
                match phase {
                    PressPhase::Began => window.press_began(
                        code,
                        &key.characters().to_string(),
                        &key.charactersIgnoringModifiers().to_string(),
                        flags,
                    ),
                    PressPhase::Ended => window.press_ended(code, flags),
                }
            }
            _ => true,
        };
        if pass {
            passed.push(press);
        }
    }
    (!passed.is_empty()).then(|| NSSet::from_retained_slice(&passed))
}

/// Markie patch: Stage Manager never shrinks a scene below its window's
/// minimum size.
fn restrict_scene_size(scene: &UIWindowScene, min: CGSize) {
    if let Some(restrictions) = scene.sizeRestrictions() {
        restrictions.setMinimumSize(min);
    }
}

/// Markie patch (lane K): a UIKit rectangle for `keyboard_support`.
fn support_rect(rect: CGRect) -> keyboard_support::Rect {
    keyboard_support::Rect::new(
        rect.origin.x as f32,
        rect.origin.y as f32,
        rect.size.width as f32,
        rect.size.height as f32,
    )
}

/// Whether UIKit can resolve corner configurations, which arrived in iOS 26.
fn reports_corner_radii(view: &UIView) -> bool {
    view.respondsToSelector(sel!(effectiveRadiusForCorner:))
}

impl Drop for IosWindow {
    fn drop(&mut self) {
        if let Some(platform) = self.platform.upgrade() {
            platform.application.unregister_window(&self.state);
        }
        let observers = std::mem::take(&mut *self.keyboard_observers.borrow_mut());
        for observer in observers {
            unsafe { NSNotificationCenter::defaultCenter().removeObserver((&*observer).as_ref()) };
        }

        *self.view_controller.ivars().0.borrow_mut() = Weak::new();
        *self.view.ivars().0.borrow_mut() = Weak::new();
        self.text_input_view.set_window(Weak::new());
        self.text_input_view.removeFromSuperview();
    }
}

impl HasWindowHandle for IosWindow {
    fn window_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError>
    {
        let view = NonNull::new(Retained::as_ptr(&self.view).cast_mut().cast::<c_void>())
            .ok_or(raw_window_handle::HandleError::Unavailable)?;
        let handle = UiKitWindowHandle::new(view);
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(handle.into()) })
    }
}

impl HasDisplayHandle for IosWindow {
    fn display_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError>
    {
        let handle = UiKitDisplayHandle::new();
        Ok(unsafe { raw_window_handle::DisplayHandle::borrow_raw(handle.into()) })
    }
}

impl PlatformWindow for IosWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.bounds.get()
    }

    fn is_maximized(&self) -> bool {
        true // iOS windows are always "maximized"
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Fullscreen(self.bounds.get())
    }

    fn content_size(&self) -> Size<Pixels> {
        self.bounds.get().size
    }

    fn resize(&mut self, _size: Size<Pixels>) {
        // iOS windows cannot be resized programmatically
    }

    fn scale_factor(&self) -> f32 {
        self.scale_factor.get()
    }

    fn appearance(&self) -> WindowAppearance {
        match unsafe { self.view.traitCollection().userInterfaceStyle() } {
            UIUserInterfaceStyle::Dark => WindowAppearance::Dark,
            _ => WindowAppearance::Light,
        }
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(Rc::new(IosDisplay::from_screen(self.window.screen())))
    }

    fn on_display_changed(&self, callback: Box<dyn FnMut()>) {
        self.display_changed_callback.set(callback);
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.mouse_position.get()
    }

    fn modifiers(&self) -> Modifiers {
        self.modifiers.get()
    }

    fn capslock(&self) -> Capslock {
        // Markie patch: the last hardware key's Caps Lock state.
        Capslock {
            on: self.capslock.get(),
        }
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.text_input_view
            .set_input_field(input_handler.focus_id());
        self.input_handler.set(input_handler);
        self.text_input_view.refresh_keyboard();
        // Markie patch (lane G): after this frame, tell UIKit about any
        // selection GPUI moved on its own.
        self.text_input_view.schedule_sync();
        // Markie patch (lane K): and keep the caret above a keyboard that
        // just came up.
        self.schedule_caret_reveal();
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        let handler = self.input_handler.take();
        self.text_input_view.refresh_keyboard();
        handler
    }

    // Markie patch (lane J): a UIKit alert. GPUI's own in-window prompt
    // cannot be answered by touch on iOS.
    fn prompt(
        &self,
        level: PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
    ) -> Option<futures::channel::oneshot::Receiver<usize>> {
        super::alert::show(&self.window, level, msg, detail, answers)
    }

    fn activate(&self) {
        self.window.makeKeyAndVisible();
    }

    fn is_active(&self) -> bool {
        self.window.isKeyWindow()
    }

    fn is_hovered(&self) -> bool {
        // Hover isn't really applicable on iOS
        false
    }

    fn set_title(&mut self, _title: &str) {
        // iOS apps don't have window titles
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }

    fn set_background_appearance(&self, _background_appearance: WindowBackgroundAppearance) {
        // Could adjust view background color
    }

    fn minimize(&self) {
        // iOS apps cannot be minimized
    }

    fn zoom(&self) {
        // iOS apps cannot be zoomed
    }

    fn toggle_fullscreen(&self) {
        // iOS apps are always fullscreen
    }

    fn is_fullscreen(&self) -> bool {
        true
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.request_frame_callback.set(callback);
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.input_callback.set(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.active_status_callback.set(callback);
    }

    fn visibility(&self) -> WindowVisibility {
        self.visibility.get()
    }

    fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
        self.visibility_callback.set(callback);
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.hover_status_callback.set(callback);
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.resize_callback.set(callback);
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.moved_callback.set(callback);
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.should_close_callback.set(callback);
    }

    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        self.hit_test_callback.set(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.close_callback.set(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.appearance_changed_callback.set(callback);
    }

    fn draw(&self, scene: &Scene) {
        self.renderer.lock().draw(scene);
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.renderer.lock().sprite_atlas().clone()
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        None
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {
        // iOS handles IME positioning automatically
    }

    fn insets(&self) -> WindowInsets {
        self.current_insets()
    }

    fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>) {
        self.insets_changed_callback.set(callback);
    }

    fn show_soft_keyboard(&self) {
        self.show_keyboard();
    }

    fn hide_soft_keyboard(&self) {
        self.hide_keyboard();
    }

    fn text_input_state_changed(&self, change: TextInputStateChange) {
        self.text_input_view.state_changed(change);
    }

    // Markie patch: GPUI offers an internal drag's files here when a lift
    // asks for them (drag_drop.rs).
    fn can_start_external_drag(&self) -> bool {
        self.drag_drop
            .borrow()
            .as_ref()
            .is_some_and(|drag_drop| drag_drop.delegate.can_offer())
    }

    fn start_external_drag(&self, payload: &gpui::ExternalDragPayload) -> bool {
        self.drag_drop
            .borrow()
            .as_ref()
            .is_some_and(|drag_drop| drag_drop.delegate.offer(payload))
    }

    fn set_text_input_configuration(&mut self, configuration: TextInputConfiguration) {
        self.text_input_view.set_configuration(&configuration);
    }
}

#[cfg(test)]
mod tests {
    use super::CallbackSlot;

    #[test]
    fn callback_is_unavailable_during_dispatch_and_restored_afterward() {
        let slot = CallbackSlot::default();
        slot.set(1);
        assert_eq!(
            slot.with(|value| {
                *value += 1;
                assert!(
                    slot.with(|_| panic!("reentered the same handler"))
                        .is_none()
                );
                *value
            }),
            Some(2)
        );
        assert_eq!(slot.with(|value| *value), Some(2));
    }

    #[test]
    fn callback_replacement_during_dispatch_is_preserved() {
        let slot = CallbackSlot::default();
        slot.set(1);
        slot.with(|_| {
            slot.set(2);
            slot.with(|value| *value += 1);
        });
        assert_eq!(slot.take(), Some(3));
    }

    #[test]
    fn withdrawing_an_in_flight_handler_does_not_restore_it() {
        let slot = CallbackSlot::default();
        slot.set(1);
        slot.with(|_| assert!(slot.take().is_none()));
        assert!(
            slot.with(|_| panic!("restored a withdrawn handler"))
                .is_none()
        );
    }

    #[test]
    fn removing_a_replacement_does_not_resurrect_the_previous_handler() {
        let slot = CallbackSlot::default();
        slot.set(1);
        slot.with(|_| {
            slot.set(2);
            assert_eq!(slot.take(), Some(2));
        });
        assert!(slot.take().is_none());
    }
}
