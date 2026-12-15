//! Markie patch (iPad lane H, ENG-9447): a two-finger pinch as the Mac's
//! trackpad magnification. UIKit reports the pinch's scale since it began;
//! GPUI's `PinchEvent` carries the change since the last step, as AppKit's
//! `magnification` does: each event scales by `1 + delta`.

/// The step between two of UIKit's cumulative pinch scales, as a ratio less
/// one, so the steps multiply to the whole pinch however many there are. A
/// scale that is not a positive number (UIKit reports 0 once the fingers
/// lift) adds nothing.
pub(crate) fn pinch_delta(last: f64, scale: f64) -> f32 {
    if !(scale.is_finite() && scale > 0. && last.is_finite() && last > 0.) {
        return 0.;
    }
    (scale / last - 1.) as f32
}

#[cfg(test)]
mod tests {
    use super::pinch_delta;

    #[test]
    fn steps_multiply_to_the_whole_pinch() {
        let scales = [1.0, 1.1, 1.25, 1.5, 2.0];
        let mut last = 1.0;
        let mut whole = 1.0;
        for s in scales {
            whole *= 1. + f64::from(pinch_delta(last, s));
            last = s;
        }
        assert!((whole - 2.0).abs() < 1e-5);
        // Pinching in is negative.
        assert!(pinch_delta(1.0, 0.8) < 0.);
    }

    #[test]
    fn a_lifted_or_broken_scale_adds_nothing() {
        assert_eq!(pinch_delta(1.2, 0.), 0.);
        assert_eq!(pinch_delta(1.2, f64::NAN), 0.);
        assert_eq!(pinch_delta(0., 1.2), 0.);
    }
}
