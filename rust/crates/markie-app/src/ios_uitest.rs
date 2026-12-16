//! iPad only: actions the XCUITest runner (rust/ios/UITests) asks for at
//! launch, for steps it cannot reach by touch yet.
//!
//! `MARKIE_UITEST_ACTIONS="open@3,export-pdf@20"` dispatches each
//! named action to the window that many seconds after launch. The title bar's
//! buttons and the hardware shortcuts that would trigger these are other
//! lanes' work (docs/rust-port/IPAD-SPIKE.md); this hook lets the Files
//! picker and export be tested without them. Paste is not here: iOS hands
//! the pasteboard only to a paste the user starts, so the tests tap the
//! keyboard's Paste button instead. Unset, it does nothing.
//!
//! `one-window@N` closes every window but the oldest, and with them their
//! scenes. A test that opens a second window leaves it up otherwise, and
//! iPadOS brings it back at every later launch, so the next tests' element
//! queries time out with two scenes up.
//!
//! `new-window@N` opens a second window, as ⌥⌘N does, so a test can leave a
//! scene session over for the next launch (LaunchLTests, lane L).

use std::time::Duration;

use gpui_kit::*;

/// The actions a test may name.
fn action(name: &str) -> Option<Box<dyn Action>> {
    Some(match name {
        "open" => Box::new(crate::actions::Open),
        "open-folder" => Box::new(crate::actions::OpenFolder),
        "export-pdf" => Box::new(crate::actions::ExportPdfLight),
        "export-html" => Box::new(crate::actions::ExportHtml),
        _ => return None,
    })
}

/// `name@seconds` pairs, separated by commas.
fn parse(spec: &str) -> Vec<(String, f32)> {
    spec.split(',')
        .filter_map(|step| {
            let (name, at) = step.trim().split_once('@')?;
            Some((name.trim().to_string(), at.trim().parse().ok()?))
        })
        .collect()
}

/// A dispatch starts from the Workspace, whose handlers take these actions.
/// Dispatching from the window's focused
/// element did not reach them on iOS.
pub fn start(window: AnyWindowHandle, workspace: Entity<crate::workspace::Workspace>, cx: &mut App) {
    let Ok(spec) = std::env::var("MARKIE_UITEST_ACTIONS") else { return };
    for (name, at) in parse(&spec) {
        if name == "one-window" {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs_f32(at.max(0.))).await;
                let _ = cx.update(close_all_but_the_oldest);
            })
            .detach();
            continue;
        }
        #[cfg(target_os = "ios")]
        if name == "new-window" {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs_f32(at.max(0.))).await;
                let _ = cx.update(crate::ios_windows::open_window);
            })
            .detach();
            continue;
        }
        let Some(action) = action(&name) else {
            eprintln!("MARKIE_UITEST_ACTIONS: unknown action {name}");
            continue;
        };
        let workspace = workspace.clone();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_secs_f32(at.max(0.))).await;
            let _ = cx.update_window(window, |_, window, cx| {
                let focus = workspace.read(cx).focus_handle.clone();
                focus.dispatch_action(&*action, window, cx)
            });
        })
        .detach();
    }
}

/// Closes every window but the one with the lowest id. Each window runs
/// this, so it must pick the same survivor from any of them.
fn close_all_but_the_oldest(cx: &mut App) {
    let windows = cx.windows();
    let Some(oldest) = windows.iter().map(|w| w.window_id().as_u64()).min() else { return };
    for handle in windows {
        if handle.window_id().as_u64() != oldest {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn parses_named_steps_and_skips_broken_ones() {
        assert_eq!(parse("open@3, export-pdf@6.5,bad,x@y"), vec![("open".to_string(), 3.0), ("export-pdf".to_string(), 6.5)]);
    }
}
