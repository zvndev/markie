//! Touch fit for the iPad (ENG-9433). Three helpers that every view shares:
//!
//! - [`TouchFit::touch_target`] grows a small control's hit area to Apple's
//!   44-point minimum without changing how it draws.
//! - [`TouchFit::on_secondary_press`] opens a right-click menu with a long
//!   press as well.
//! - [`TouchFit::pointer_tooltip`] keeps a tooltip for the pointer only.
//!
//! [`TOUCH`] is a compile-time check, like gpui-base's `is_mobile`. It is
//! false on the Mac, so the touch branches never run there and the Mac
//! draws, hit-tests and behaves exactly as before.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use gpui_kit::*;

/// Whether this build is for touch first: the iPad.
pub const TOUCH: bool = cfg!(target_os = "ios");

/// Apple's minimum tap target, in points.
pub const MIN_TARGET: f32 = 44.;

pub trait TouchFit: ParentElement + InteractiveElement + Sized {
    /// On touch, lets a tap up to 44 points around this control's centre
    /// press it. The control draws and lays out as before: nothing changes
    /// but where a finger can land. A tap inside another control still goes
    /// to that control; a tap between two goes to the nearer.
    fn touch_target(self) -> Self {
        if TOUCH { self.child(target_ring()) } else { self }
    }

    /// The right-click handler, which a long press also runs on touch.
    fn on_secondary_press(self, listener: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> Self {
        if !TOUCH {
            return self.on_mouse_down(MouseButton::Right, listener);
        }
        let listener = Rc::new(listener);
        let right = listener.clone();
        self.on_mouse_down(MouseButton::Right, move |event, window, cx| right(event, window, cx))
            .child(long_press_layer(listener))
    }

    /// On touch, a finger drag that starts within `reach` points across
    /// this element (and as far down, for one shorter than that): a thin
    /// resize strip or a small handle a finger can still grab. The
    /// listener sees the start, then the moves and ends of any claimed drag,
    /// and ignores those it did not start.
    /// A mouse drag on the Mac is untouched.
    fn on_touch_drag(self, reach: f32, listener: impl Fn(&TouchDragEvent, &mut Window, &mut App) + 'static) -> Self {
        if TOUCH { self.child(touch_drag_layer(reach, Rc::new(listener))) } else { self }
    }

    /// A tooltip on the Mac; none on touch, where a tap would leave it on
    /// screen. gpui-base turns its own tooltips off the same way.
    fn pointer_tooltip(self, build: impl Fn(&mut Window, &mut App) -> AnyView + 'static) -> Self
    where
        Self: StatefulInteractiveElement,
    {
        if TOUCH { self } else { self.tooltip(build) }
    }
}

impl<E: ParentElement + InteractiveElement + Sized> TouchFit for E {}

/// The 44-point square, or the control itself where that is larger, centred
/// on the control.
pub fn grown(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let min = px(MIN_TARGET);
    let size = size(bounds.size.width.max(min), bounds.size.height.max(min));
    Bounds::new(bounds.center() - point(size.width / 2., size.height / 2.), size)
}

/// Which of the targets whose grown area holds `at` gets the tap. None when
/// `at` is inside one of them already: that control has it.
pub fn winner(at: Point<Pixels>, candidates: impl IntoIterator<Item = Bounds<Pixels>>) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (i, inner) in candidates.into_iter().enumerate() {
        if inner.contains(&at) {
            return None;
        }
        let dx = (inner.left() - at.x).max(at.x - inner.right()).max(px(0.));
        let dy = (inner.top() - at.y).max(at.y - inner.bottom()).max(px(0.));
        let distance = f32::from(dx).hypot(f32::from(dy));
        if best.is_none_or(|(_, d)| distance < d) {
            best = Some((i, distance));
        }
    }
    best.map(|(i, _)| i)
}

/// A target drawn in a recent frame: its grown hitbox and its own bounds.
#[derive(Clone)]
struct Ring {
    window: WindowId,
    hitbox: Hitbox,
    inner: Bounds<Pixels>,
}

/// Hitbox ids grow for the life of a window, so an entry from an older
/// frame never answers `is_hovered_at` for the frame on screen. The cap
/// keeps the last few frames, which is all arbitration needs.
const RING_CAP: usize = 4096;

thread_local! {
    static RINGS: RefCell<VecDeque<Ring>> = const { RefCell::new(VecDeque::new()) };
    /// A tap that started on a ring and goes to its control's centre.
    static REDIRECT: RefCell<Option<(WindowId, Point<Pixels>)>> = const { RefCell::new(None) };
}

fn target_ring() -> impl IntoElement {
    canvas(
        |inner, window, _| {
            let hitbox = window.insert_hitbox(grown(inner), HitboxBehavior::Normal);
            let ring = Ring { window: window.window_handle().window_id(), hitbox: hitbox.clone(), inner };
            RINGS.with_borrow_mut(|rings| {
                rings.push_back(ring);
                while rings.len() > RING_CAP {
                    rings.pop_front();
                }
            });
            (hitbox, inner)
        },
        |_, (hitbox, inner), window, _| {
            // Capture runs before any control sees the press, so a tap on the
            // ring alone can be moved to the control's centre whole.
            let ring = hitbox.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                    return;
                }
                if !is_mine(&ring, event.position, window) {
                    return;
                }
                cx.stop_propagation();
                let id = window.window_handle().window_id();
                REDIRECT.with_borrow_mut(|r| *r = Some((id, inner.center())));
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                    return;
                }
                let id = window.window_handle().window_id();
                let center = inner.center();
                // A tap lifts where it went down, inside the same ring.
                if REDIRECT.with_borrow(|r| *r) != Some((id, center)) || !hitbox.bounds.contains(&event.position) {
                    return;
                }
                REDIRECT.with_borrow_mut(|r| *r = None);
                cx.stop_propagation();
                let click_count = event.click_count;
                window.defer(cx, move |window, cx| {
                    window.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            button: MouseButton::Left,
                            position: center,
                            modifiers: Modifiers::default(),
                            click_count,
                            first_mouse: false,
                        }),
                        cx,
                    );
                    window.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            button: MouseButton::Left,
                            position: center,
                            modifiers: Modifiers::default(),
                            click_count,
                        }),
                        cx,
                    );
                });
            });
        },
    )
    .absolute()
    .inset_0()
}

/// Whether a press at `at` lands on this ring only, and this target is the
/// nearest of the rings there.
fn is_mine(hitbox: &Hitbox, at: Point<Pixels>, window: &Window) -> bool {
    if !hitbox.is_hovered_at(at, window) {
        return false;
    }
    let id = window.window_handle().window_id();
    let live: Vec<Ring> = RINGS.with_borrow(|rings| {
        rings
            .iter()
            .filter(|r| r.window == id && r.hitbox.bounds.contains(&at) && r.hitbox.is_hovered_at(at, window))
            .cloned()
            .collect()
    });
    match winner(at, live.iter().map(|r| r.inner)) {
        Some(i) => live[i].hitbox.id == hitbox.id,
        None => false,
    }
}

/// Runs `listener` as a right-click when a long press starts on its parent.
fn long_press_layer(listener: Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                if phase.bubble()
                    && event.phase == TouchPhase::Started
                    && !window.default_prevented()
                    && hitbox.is_hovered(window)
                {
                    // Claimed: the press does not also become a tap or a drag.
                    window.prevent_default();
                    let down = MouseDownEvent {
                        button: MouseButton::Right,
                        position: event.start_position,
                        modifiers: Modifiers::default(),
                        click_count: 1,
                        first_mouse: false,
                    };
                    listener(&down, window, cx);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// Claims a finger drag that starts on its parent, widened to `reach`.
fn touch_drag_layer(reach: f32, listener: Rc<dyn Fn(&TouchDragEvent, &mut Window, &mut App)>) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            // Lane H: a small square (a picture's resize corner) grows both
            // ways, so a finger can land on it; a tall strip only widens.
            let width = bounds.size.width.max(px(reach));
            let height = bounds.size.height.max(px(reach));
            let wide = Bounds::new(point(bounds.center().x - width / 2., bounds.center().y - height / 2.), size(width, height));
            window.insert_hitbox(wide, HitboxBehavior::Normal)
        },
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                if event.phase == TouchPhase::Started {
                    if window.default_prevented() || !hitbox.is_hovered(window) {
                        return;
                    }
                    // Claimed: the finger resizes instead of scrolling.
                    window.prevent_default();
                }
                // The drag redraws this element, so whether it is under way is
                // the listener's state to keep, not this layer's: later phases
                // always go to it, and it ignores a drag it did not start.
                listener(event, window, cx);
            });
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    // Named, not globbed: gpui's own `test` macro would shadow the std one.
    use super::{TOUCH, grown, winner};
    use gpui_kit::{Bounds, Pixels, point, px, size};

    fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn the_mac_build_is_not_touch() {
        assert_eq!(TOUCH, cfg!(target_os = "ios"));
    }

    #[test]
    fn a_small_control_grows_to_44_points_around_its_centre() {
        let g = grown(b(100., 10., 28., 28.));
        assert_eq!(g, b(92., 2., 44., 44.));
        // A wide button grows only in height.
        assert_eq!(grown(b(0., 0., 120., 32.)), b(0., -6., 120., 44.));
        // A big one is left alone.
        assert_eq!(grown(b(0., 0., 60., 50.)), b(0., 0., 60., 50.));
    }

    #[test]
    fn a_tap_inside_a_control_stays_with_it() {
        let left = b(0., 0., 28., 28.);
        let right = b(30., 0., 28., 28.);
        assert_eq!(winner(point(px(31.), px(10.)), [left, right]), None);
    }

    #[test]
    fn a_tap_between_two_controls_goes_to_the_nearer() {
        let left = b(0., 0., 28., 28.);
        let right = b(40., 0., 28., 28.);
        assert_eq!(winner(point(px(30.), px(10.)), [left, right]), Some(0));
        assert_eq!(winner(point(px(37.), px(10.)), [left, right]), Some(1));
        // Below a row of buttons: the one above the finger.
        assert_eq!(winner(point(px(50.), px(34.)), [left, right]), Some(1));
    }
}
