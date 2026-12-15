//! Markie patch (lane G, ENG-9434): platform-free rules for iOS text
//! selection, kept out of `ios/` so their tests run on the host.

/// Where an edit menu entry goes. iOS's page one holds about five entries,
/// and the iPad spec wants Look Up and Share on it, so the order is Cut, Copy
/// and Paste, then Look Up, then Share, then Replace, then Translate, Find and
/// Search Web, then everything else, with Select and Select All last. A
/// stock text view keeps iOS's own grouping (Replace and AutoFill before Look
/// Up), which pushes Look Up and Share to page two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MenuGroup {
    Edit,
    LookUp,
    Share,
    Replace,
    Translate,
    Other,
    Select,
}

/// The group of a command, by its action selector, when the selector says.
pub fn command_group(action: &str) -> Option<MenuGroup> {
    match action {
        "cut:" | "copy:" | "paste:" | "delete:" | "pasteAndMatchStyle:" => Some(MenuGroup::Edit),
        "select:" | "selectAll:" => Some(MenuGroup::Select),
        _ => {
            let lower = action.to_ascii_lowercase();
            if lower.contains("share") {
                Some(MenuGroup::Share)
            } else if lower.contains("define") || lower.contains("lookup") {
                Some(MenuGroup::LookUp)
            } else if lower.contains("translate")
                || lower.contains("searchweb")
                || lower.contains("findselected")
            {
                Some(MenuGroup::Translate)
            } else if lower.contains("replace") {
                Some(MenuGroup::Replace)
            } else {
                None
            }
        }
    }
}

/// Sorts entries into their groups, keeping each group's own order, and
/// drops empty groups.
pub fn group_entries<T>(entries: Vec<(MenuGroup, T)>) -> Vec<(MenuGroup, Vec<T>)> {
    let mut groups: Vec<(MenuGroup, Vec<T>)> = Vec::new();
    let mut entries = entries;
    // A stable sort keeps UIKit's order inside each group.
    entries.sort_by_key(|(group, _)| *group);
    for (group, entry) in entries {
        match groups.last_mut() {
            Some((last, items)) if *last == group => items.push(entry),
            _ => groups.push((group, vec![entry])),
        }
    }
    groups
}

/// How close to the top or bottom of the text a selection drag must come to
/// scroll it, in points.
pub const AUTOSCROLL_ZONE: f32 = 48.;
/// The most one autoscroll step moves, in points (at 30 steps a second).
pub const AUTOSCROLL_MAX_STEP: f32 = 24.;

/// How far a drag must move toward an edge before that edge scrolls, in
/// points, so a sideways drag along a line near the edge stays put.
pub const AUTOSCROLL_INTENT: f32 = 6.;

/// How far to scroll the text in one step while a selection drag that began
/// at `began` rests at `y`, with the visible text running from `top` to
/// `bottom`. Positive scrolls toward the start (it reveals text above),
/// negative toward the end, zero when the finger is clear of both edges or
/// has not moved toward the one it is near. The deeper the finger is in the
/// zone, or past the edge, the faster it goes.
pub fn autoscroll_step(y: f32, began: f32, top: f32, bottom: f32) -> f32 {
    if bottom - top < AUTOSCROLL_ZONE * 3. {
        return 0.;
    }
    let speed = |depth: f32| AUTOSCROLL_MAX_STEP * (depth / AUTOSCROLL_ZONE).clamp(0.15, 1.);
    if y < top + AUTOSCROLL_ZONE && y < began - AUTOSCROLL_INTENT {
        speed(top + AUTOSCROLL_ZONE - y)
    } else if y > bottom - AUTOSCROLL_ZONE && y > began + AUTOSCROLL_INTENT {
        -speed(y - (bottom - AUTOSCROLL_ZONE))
    } else {
        0.
    }
}

/// Which end of a selection a drag that began at `(x, y)` moves: true for
/// the end, false for the start. `start` and `end` are the centres of the
/// carets at either end.
pub fn drags_end(x: f32, y: f32, start: (f32, f32), end: (f32, f32)) -> bool {
    let distance = |(cx, cy): (f32, f32)| (cx - x).powi(2) + (cy - y).powi(2);
    distance(end) <= distance(start)
}

/// How near a handle's knob a press still grabs that handle, in points. The
/// knob sits just above the start caret and just below the end one.
pub const HANDLE_REACH: f32 = 24.;
/// How near the caret line itself a press grabs that end, in points.
pub const CARET_REACH: f32 = 8.;

/// Whether a press at `(x, y)` on the selection is in its body, clear of both
/// handles: the press that lifts the selected text for a drag, as in
/// UITextView. `start` and `end` are the carets at either end, as
/// `(x, y, width, height)`.
pub fn in_selection_body(x: f32, y: f32, start: (f32, f32, f32, f32), end: (f32, f32, f32, f32)) -> bool {
    let near_line = |(cx, cy, cw, ch): (f32, f32, f32, f32)| {
        (x - (cx + cw / 2.)).abs() <= CARET_REACH && y >= cy && y <= cy + ch
    };
    let (sx, sy, sw, _) = start;
    let on_start_knob =
        (x - (sx + sw / 2.)).abs() <= HANDLE_REACH && y >= sy - HANDLE_REACH && y <= sy + CARET_REACH;
    let (ex, ey, ew, eh) = end;
    let on_end_knob = (x - (ex + ew / 2.)).abs() <= HANDLE_REACH
        && y >= ey + eh - CARET_REACH
        && y <= ey + eh + HANDLE_REACH;
    !(on_start_knob || on_end_knob || near_line(start) || near_line(end))
}

/// Seconds and points within which a tap continues the last one into a
/// double or triple tap. GPUI's touch recognizer counts taps the same way.
pub const MULTI_TAP_INTERVAL: f64 = 0.4;
pub const MULTI_TAP_SLOP: f32 = 16.;

/// Whether a touch that begins `elapsed` seconds after the last tap ended,
/// `(dx, dy)` points from it, may be the next tap of a double or triple tap.
/// Such a touch is GPUI's, so it counts the taps, even when it lands on the
/// caret or the word the first tap selected.
pub fn continues_taps(elapsed: f64, dx: f32, dy: f32) -> bool {
    elapsed <= MULTI_TAP_INTERVAL && dx.hypot(dy) <= MULTI_TAP_SLOP
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_find_their_group() {
        assert_eq!(command_group("copy:"), Some(MenuGroup::Edit));
        assert_eq!(command_group("selectAll:"), Some(MenuGroup::Select));
        assert_eq!(command_group("_define:"), Some(MenuGroup::LookUp));
        assert_eq!(command_group("_translate:"), Some(MenuGroup::Translate));
        assert_eq!(command_group("_searchWeb:"), Some(MenuGroup::Translate));
        assert_eq!(command_group("findSelected:"), Some(MenuGroup::Translate));
        assert_eq!(command_group("_share:"), Some(MenuGroup::Share));
        assert_eq!(command_group("_promptForReplace:"), Some(MenuGroup::Replace));
        assert_eq!(command_group("toggleBoldface:"), None);
    }

    #[test]
    fn look_up_and_share_follow_paste() {
        // UIKit's suggested order.
        let entries = vec![
            (MenuGroup::Edit, "Cut"),
            (MenuGroup::Edit, "Copy"),
            (MenuGroup::Edit, "Paste"),
            (MenuGroup::Select, "Select All"),
            (MenuGroup::Replace, "Replace…"),
            (MenuGroup::Other, "Format"),
            (MenuGroup::LookUp, "Look Up"),
            (MenuGroup::Translate, "Translate"),
            (MenuGroup::Share, "Share…"),
        ];
        let order: Vec<_> = group_entries(entries).into_iter().flat_map(|(_, items)| items).collect();
        assert_eq!(
            order,
            ["Cut", "Copy", "Paste", "Look Up", "Share…", "Replace…", "Translate", "Format", "Select All"]
        );
    }

    #[test]
    fn autoscroll_only_near_the_edges() {
        // Dragged up from 500 or down from 500.
        assert_eq!(autoscroll_step(400., 500., 100., 900.), 0.);
        assert!(autoscroll_step(110., 500., 100., 900.) > 0.);
        assert!(autoscroll_step(890., 500., 100., 900.) < 0.);
        // Past the edge runs at full speed.
        assert_eq!(autoscroll_step(2000., 500., 100., 900.), -AUTOSCROLL_MAX_STEP);
        assert_eq!(autoscroll_step(-50., 500., 100., 900.), AUTOSCROLL_MAX_STEP);
        // Deeper is faster.
        assert!(autoscroll_step(895., 500., 100., 900.) < autoscroll_step(860., 500., 100., 900.));
        // Too short a viewport never scrolls.
        assert_eq!(autoscroll_step(105., 500., 100., 200.), 0.);
    }

    #[test]
    fn a_sideways_drag_near_an_edge_stays_put() {
        assert_eq!(autoscroll_step(124., 124., 100., 900.), 0.);
        assert_eq!(autoscroll_step(126., 124., 100., 900.), 0.);
        assert!(autoscroll_step(110., 124., 100., 900.) > 0.);
        // Moving away from the edge it is near never scrolls toward it.
        assert_eq!(autoscroll_step(880., 890., 100., 900.), 0.);
    }

    #[test]
    fn a_drag_moves_the_nearer_end() {
        assert!(drags_end(300., 520., (100., 200.), (310., 500.)));
        assert!(!drags_end(90., 190., (100., 200.), (310., 500.)));
    }

    #[test]
    fn quick_taps_in_one_place_continue() {
        assert!(continues_taps(0.2, 3., 4.));
        assert!(!continues_taps(0.6, 0., 0.));
        assert!(!continues_taps(0.1, 30., 0.));
    }

    #[test]
    fn a_press_between_the_handles_is_in_the_body() {
        // "charlie": carets at x 247 and 295, on the line from y 268 to 290.
        let start = (246., 268., 2., 22.);
        let end = (294., 268., 2., 22.);
        assert!(in_selection_body(269., 280., start, end));
        // The start knob above the start caret, the end knob below the end
        // one, and the caret lines themselves.
        assert!(!in_selection_body(247., 261., start, end));
        assert!(!in_selection_body(296., 298., start, end));
        assert!(!in_selection_body(250., 280., start, end));
    }
}
