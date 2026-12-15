//! Markie patch (lane J): `PlatformWindow::prompt` as a UIKit alert.
//!
//! With no platform prompt, GPUI draws its own in the window, but on iOS a
//! tap on its buttons falls through to the view under it, so the prompt can
//! never be answered by touch. A `UIAlertController` takes touches, the
//! hardware keyboard's Return (the preferred action) and Escape (the cancel
//! action), and VoiceOver, as every iPad app's alerts do.

use block2::RcBlock;
use futures::channel::oneshot;
use gpui::{PromptButton, PromptLevel};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::msg_send;
use objc2_foundation::NSString;
use objc2_ui_kit::UIWindow;
use std::cell::RefCell;
use std::rc::Rc;

/// `UIAlertControllerStyleAlert`.
const STYLE_ALERT: isize = 1;
/// `UIAlertActionStyle`: default and cancel.
const ACTION_DEFAULT: isize = 0;
const ACTION_CANCEL: isize = 1;

/// UIKit allows one cancel action per alert; any further cancel button is a
/// plain one. The index each button answers with is its place in `answers`.
fn styles(answers: &[PromptButton]) -> Vec<isize> {
    let mut cancel_taken = false;
    answers
        .iter()
        .map(|answer| match answer {
            PromptButton::Cancel(_) if !cancel_taken => {
                cancel_taken = true;
                ACTION_CANCEL
            }
            _ => ACTION_DEFAULT,
        })
        .collect()
}

/// Shows the alert over `window`'s front-most view controller. `None` when
/// there is nothing to present it on, so GPUI falls back to its own prompt.
pub(super) fn show(
    window: &UIWindow,
    _level: PromptLevel,
    msg: &str,
    detail: Option<&str>,
    answers: &[PromptButton],
) -> Option<oneshot::Receiver<usize>> {
    let mut controller = window.rootViewController()?;
    while let Some(presented) = controller.presentedViewController() {
        controller = presented;
    }
    let alert_class = AnyClass::get(c"UIAlertController")?;
    let action_class = AnyClass::get(c"UIAlertAction")?;
    let (tx, rx) = oneshot::channel();
    let tx = Rc::new(RefCell::new(Some(tx)));
    let title = NSString::from_str(msg);
    let message = detail.map(NSString::from_str);
    // SAFETY: plain UIKit calls on the main thread (GPUI prompts from its
    // window), with retained arguments that outlive each call.
    unsafe {
        let alert: Option<Retained<AnyObject>> = msg_send![
            alert_class,
            alertControllerWithTitle: &*title,
            message: message.as_deref(),
            preferredStyle: STYLE_ALERT
        ];
        let alert = alert?;
        let styles = styles(answers);
        for (ix, (answer, style)) in answers.iter().zip(styles).enumerate() {
            let tx = tx.clone();
            let handler = RcBlock::new(move |_action: *mut AnyObject| {
                if let Some(tx) = tx.borrow_mut().take() {
                    tx.send(ix).ok();
                }
            });
            let label = NSString::from_str(answer.label());
            let action: Option<Retained<AnyObject>> =
                msg_send![action_class, actionWithTitle: &*label, style: style, handler: &*handler];
            let Some(action) = action else { continue };
            let _: () = msg_send![&*alert, addAction: &*action];
            // Return answers with the Ok button, as Return does on the Mac.
            if matches!(answer, PromptButton::Ok(_)) {
                let _: () = msg_send![&*alert, setPreferredAction: &*action];
            }
        }
        let _: () = msg_send![
            &*controller,
            presentViewController: &*alert,
            animated: true,
            completion: std::ptr::null::<AnyObject>()
        ];
    }
    Some(rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_cancel_is_a_cancel_action() {
        let answers = [PromptButton::ok("Save"), PromptButton::cancel("Cancel"), PromptButton::cancel("Don't Save")];
        assert_eq!(styles(&answers), vec![ACTION_DEFAULT, ACTION_CANCEL, ACTION_DEFAULT]);
    }
}
