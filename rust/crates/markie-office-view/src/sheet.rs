//! Which blocks of the sheet the Word view builds in a frame (ENG-9512).
//!
//! A document is one sheet of blocks. Building every block every frame made
//! a frame cost grow with the document: about 45 ms at 50 pages and 490 ms
//! at 500 on the iPad simulator. Now a frame builds the blocks on screen with
//! half a screen to spare either way, the blocks around the caret and the
//! selection's anchor (arrow keys and the input method look there), and a
//! small batch of blocks not measured yet. Each run of other blocks is one
//! spacer as tall as those blocks were when they were last drawn, so the
//! sheet is as tall as before and every block sits where it did.
//!
//! Heights are measured, not computed: a drawn block reports its laid-out
//! height, which holds until the block's content, the zoom, the view mode or
//! the sheet's width changes. A block not drawn yet counts as an estimate
//! from its text, and a batch a frame measures the whole document over the
//! first frames after opening. Those blocks are laid out hidden and out of
//! the flow, where they move nothing; the next frame takes their heights and
//! moves the scroll by what changed above the view, so it holds still. A
//! block whose content changed is drawn in the flow at once, wherever it is,
//! so what follows it moves as it did when every block was drawn.

use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

use markie_office::model::{Paragraph, Run, RunStyle};

/// Blocks not measured yet that one frame draws besides those near the view.
pub const MEASURE_PER_FRAME: usize = 48;

/// One block of the sheet as the view last knew it.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    /// The block's id: its paragraph's or its table's.
    pub id: String,
    /// A fingerprint of everything in the document its height depends on.
    pub stamp: u64,
    /// The laid-out height at the sheet's zoom, mode and width, once drawn.
    pub height: Option<f32>,
    /// What it counts as until then.
    pub guess: f32,
    /// The guess is an estimate (from the text, another zoom or another
    /// width), not this block's height before its content changed.
    pub estimated: bool,
    /// Page view: where the block may break across pages, as distances from
    /// its top (each line's or row's bottom), as last measured or scaled
    /// from another zoom; `None` until then.
    pub cuts: Option<Rc<[f32]>>,
    /// Page view: its spacing and Word's keep rules (view_page.rs).
    pub meta: Option<Rc<crate::view::PageMeta>>,
    /// Page view: where the lines holding its footnotes' marks end, as
    /// distances from its top, by each mark's byte, as last measured.
    pub marks: Option<Rc<[(usize, f32)]>>,
    /// Page view: where a table's rows may break inside them, as distances
    /// from its top, as last measured (`pages::Flow::splits`).
    pub splits: Option<Rc<[f32]>>,
}

impl Slot {
    pub fn size(&self) -> f32 {
        self.height.unwrap_or(self.guess)
    }
}

/// A frame's sheet from top to bottom: blocks to draw and space for the rest.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Space(f32),
    Draw(usize),
    /// Lay out hidden at this top, over the space it counts as, to measure it.
    Float(usize, f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub pieces: Vec<Piece>,
    /// Blocks are left unmeasured: draw another batch next frame.
    pub more: bool,
    /// The first block of the caret's room, when it was given the far
    /// reach: where the text laid out around the caret starts.
    pub cover: Option<usize>,
}

/// Where every block starts, and the sheet's height last.
pub fn tops(slots: &[Slot]) -> Vec<f32> {
    let mut out = Vec::with_capacity(slots.len() + 1);
    let mut y = 0.0;
    for slot in slots {
        out.push(y);
        y += slot.size();
    }
    out.push(y);
    out
}

/// The frame's pieces, for a frame that needs no relayout above the view.
#[cfg(test)]
pub fn plan(slots: &[Slot], view: Range<f32>, spare: f32, near: &[usize], budget: usize) -> Plan {
    plan_from(slots, view, spare, near, spare, budget, false)
}

/// The frame's pieces. `view` is the part of the sheet's content on screen,
/// `spare` the room drawn beyond it either way, and `near` the blocks whose
/// surroundings are drawn wherever they are (the caret's block and the
/// anchor's): within `spare`, or within `far` for one outside the view's
/// room. A frame that is about to reveal a far caret passes a screen as
/// `far`, so wherever the reveal scrolls, the text it shows was laid out in
/// this frame, as the reveal saw it.
///
/// With `above` set, every block above the view is drawn in the flow too:
/// the frame after the zoom, the view mode or the sheet's width changed,
/// when every height is an estimate. Those blocks then sit at their laid-out
/// heights under the scroll offset, as when every block was drawn, so the
/// view lands on the same text. It costs that one frame what every frame
/// cost before.
pub fn plan_from(slots: &[Slot], view: Range<f32>, spare: f32, near: &[usize], far: f32, budget: usize, above: bool) -> Plan {
    let tops = tops(slots);
    let room = (view.start - spare, view.end + spare);
    let mut windows = vec![room];
    let mut cover = None;
    for (n, &block) in near.iter().enumerate().filter(|&(_, &b)| b < slots.len()) {
        let (top, bottom) = (tops[block], tops[block + 1]);
        let reach = if bottom >= room.0 && top <= room.1 { spare } else { far.max(spare) };
        if n == 0 && reach > spare {
            // The first block that reaches into the room, as `seen` counts it
            // below. A room from the first block on leaves nothing above it out.
            cover = Some(tops[1..].partition_point(|&b| b < top - reach)).filter(|&first| first > 0);
        }
        windows.push((top - reach, bottom + reach));
    }
    let mut pieces = Vec::new();
    let mut space = 0.0f32;
    let mut budget = budget;
    let mut more = false;
    for (i, slot) in slots.iter().enumerate() {
        let (top, bottom) = (tops[i], tops[i + 1]);
        let is_near = near.contains(&i);
        let seen = is_near || (above && top < view.start) || windows.iter().any(|&(lo, hi)| bottom >= lo && top <= hi);
        let unmeasured = slot.height.is_none();
        let float = Piece::Float(i, top);
        let piece = if seen {
            // An estimate wholly above the view would move it when drawn.
            if unmeasured && slot.estimated && bottom <= view.start && !is_near && !above { Some(float) } else { Some(Piece::Draw(i)) }
        } else if unmeasured && !slot.estimated {
            Some(Piece::Draw(i))
        } else if unmeasured {
            if budget > 0 {
                budget -= 1;
                Some(float)
            } else {
                more = true;
                None
            }
        } else {
            None
        };
        match piece {
            Some(Piece::Draw(i)) => {
                if space > 0.0 {
                    pieces.push(Piece::Space(space));
                    space = 0.0;
                }
                pieces.push(Piece::Draw(i));
            }
            Some(float) => {
                pieces.push(float);
                space += slot.size();
            }
            None => space += slot.size(),
        }
    }
    if space > 0.0 {
        pieces.push(Piece::Space(space));
    }
    Plan { pieces, more, cover }
}

/// The block that reaches `y`, in the sheet as last frame laid it out: the
/// blocks it measured out of the flow (`floated`: block and the size it
/// counted as) at the size they counted as then, every other block at its
/// size now. The view's top is found this way at the start of a frame, after
/// whatever moved the scroll since the last one (a wheel, the scrollbar).
pub fn anchor_at(slots: &[Slot], floated: &[(usize, f32)], y: f32) -> usize {
    let mut floated = floated.iter().peekable();
    let mut top = 0.0;
    for (i, slot) in slots.iter().enumerate() {
        while floated.next_if(|(f, _)| *f < i).is_some() {}
        let size = floated.next_if(|(f, _)| *f == i).map_or(slot.size(), |(_, counted)| *counted);
        if top + size > y {
            return i;
        }
        top += size;
    }
    slots.len().saturating_sub(1)
}

/// How far blocks measured out of the flow last frame (`floated`: block and
/// the size it counted as) moved the view's anchor block down, now that their
/// heights take their place: the scroll moves as far, so the view holds still.
pub fn settled_shift(floated: &[(usize, f32)], slots: &[Slot], anchor: usize) -> f32 {
    floated
        .iter()
        .filter(|(i, _)| *i < anchor)
        .filter_map(|&(i, counted)| slots.get(i).and_then(|s| s.height).map(|h| h - counted))
        .sum()
}

/// The blocks a plan measures out of the flow, and the size each counts as.
pub fn floated(pieces: &[Piece], slots: &[Slot]) -> Vec<(usize, f32)> {
    pieces.iter().filter_map(|p| if let Piece::Float(i, _) = p { Some((*i, slots[*i].size())) } else { None }).collect()
}

/// Feeds a value's `Debug` text to a hasher without building the string.
/// The Word looks a file carries (`ParagraphDisplay`, `RunDisplay`, a
/// table's and its cells') hold floats and grow a field at a time; hashing
/// them whole means a new look can never leave a stale height behind.
pub fn hash_debug<H: Hasher>(h: &mut H, value: &dyn std::fmt::Debug) {
    struct Feed<'a, H: Hasher>(&'a mut H);
    impl<H: Hasher> std::fmt::Write for Feed<'_, H> {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0.write(s.as_bytes());
            Ok(())
        }
    }
    let _ = std::fmt::write(&mut Feed(h), format_args!("{value:?}"));
}

/// A fingerprint of what a paragraph's height depends on: its shown text and
/// runs, style, spacing, alignment, list and Word looks.
pub fn hash_paragraph(h: &mut impl Hasher, paragraph: &Paragraph, original_view: bool) {
    let (text, runs) = match (&paragraph.original_runs, original_view) {
        (Some(runs), true) => (paragraph.original_text.as_deref().unwrap_or(&paragraph.text), runs.as_slice()),
        _ => (paragraph.text.as_str(), paragraph.runs.as_slice()),
    };
    paragraph.id.hash(h);
    text.hash(h);
    paragraph.style_id.hash(h);
    paragraph.alignment.hash(h);
    for value in [paragraph.spacing_before_points, paragraph.spacing_after_points, paragraph.line_spacing_multiple] {
        value.map(f64::to_bits).hash(h);
    }
    paragraph.list_kind.map(|k| k as u8).hash(h);
    paragraph.list_level.hash(h);
    paragraph.list_number.hash(h);
    hash_debug(h, &paragraph.display);
    runs.len().hash(h);
    for run in runs {
        hash_run(h, run);
    }
}

fn hash_run(h: &mut impl Hasher, run: &Run) {
    run.text.len().hash(h);
    hash_style(h, &run.style);
    run.resolved_style.is_some().hash(h);
    if let Some(style) = &run.resolved_style {
        hash_style(h, style);
    }
    run.hyperlink_id.is_some().hash(h);
    run.page_breaks.len().hash(h);
    hash_debug(h, &run.display);
}

fn hash_style(h: &mut impl Hasher, style: &RunStyle) {
    style.bold.hash(h);
    style.italic.hash(h);
    style.underline.hash(h);
    style.color.hash(h);
    style.font_family.hash(h);
    style.font_size_points.map(f64::to_bits).hash(h);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slots(heights: &[Option<f32>]) -> Vec<Slot> {
        heights.iter().enumerate().map(|(i, h)| Slot { id: format!("p{i}"), stamp: 0, height: *h, guess: 10.0, estimated: true, cuts: None, meta: None, marks: None, splits: None }).collect()
    }

    #[test]
    fn draws_what_is_in_view_and_spaces_the_rest() {
        let s = slots(&[Some(100.0); 10]);
        let plan = plan(&s, 250.0..450.0, 0.0, &[], 0);
        assert_eq!(plan.pieces, vec![Piece::Space(200.0), Piece::Draw(2), Piece::Draw(3), Piece::Draw(4), Piece::Space(500.0)]);
        assert_eq!(anchor_at(&s, &[], 250.0), 2);
        assert!(!plan.more);
        // The sheet keeps its height.
        let total: f32 = plan.pieces.iter().map(|p| match p {
            Piece::Space(h) => *h,
            Piece::Draw(i) => s[*i].size(),
            Piece::Float(..) => 0.0,
        }).sum();
        assert_eq!(total, 1000.0);
    }

    #[test]
    fn spare_room_is_drawn_either_way() {
        let s = slots(&[Some(100.0); 10]);
        let plan = plan(&s, 450.0..550.0, 100.0, &[], 0);
        assert_eq!(plan.pieces, vec![Piece::Space(300.0), Piece::Draw(3), Piece::Draw(4), Piece::Draw(5), Piece::Draw(6), Piece::Space(300.0)]);
    }

    #[test]
    fn the_caret_block_and_its_neighbours_are_drawn_off_screen() {
        let s = slots(&[Some(100.0); 20]);
        let plan = plan(&s, 0.0..150.0, 0.0, &[15], 0);
        assert_eq!(plan.pieces, vec![Piece::Draw(0), Piece::Draw(1), Piece::Space(1200.0), Piece::Draw(14), Piece::Draw(15), Piece::Draw(16), Piece::Space(300.0)]);
        // A block just inside the spare room either way is drawn too.
        let plan = super::plan(&s, 0.0..150.0, 150.0, &[15], 0);
        assert!(plan.pieces.contains(&Piece::Draw(13)) && plan.pieces.contains(&Piece::Draw(17)));
    }

    #[test]
    fn unmeasured_blocks_are_measured_a_batch_a_frame_out_of_the_flow() {
        let mut heights = vec![Some(100.0); 3];
        heights.extend([None; 5]);
        let s = slots(&heights);
        let plan = plan(&s, 0.0..150.0, 0.0, &[], 2);
        // Floated blocks lie over the space they count as.
        assert_eq!(plan.pieces, vec![Piece::Draw(0), Piece::Draw(1), Piece::Float(3, 300.0), Piece::Float(4, 310.0), Piece::Space(150.0)]);
        assert_eq!(floated(&plan.pieces, &s), vec![(3, 10.0), (4, 10.0)]);
        assert!(plan.more);
        let all = super::plan(&s, 0.0..150.0, 0.0, &[], 10);
        assert!(!all.more);
    }

    #[test]
    fn estimates_above_the_view_are_measured_out_of_the_flow() {
        let mut s = slots(&[None, None, Some(100.0), None, None]);
        // Blocks 0 and 1 count as 10 each, so the view at 25 starts in block 2.
        let plan = plan(&s, 25.0..60.0, 70.0, &[], 0);
        assert_eq!(plan.pieces, vec![Piece::Float(0, 0.0), Piece::Float(1, 10.0), Piece::Space(20.0), Piece::Draw(2), Piece::Draw(3), Piece::Draw(4)]);
        assert_eq!(anchor_at(&s, &floated(&plan.pieces, &s), 25.0), 2);
        // A changed block keeps its old height as its guess and is drawn in the flow.
        s[0].estimated = false;
        s[1].estimated = false;
        let plan = super::plan(&s, 25.0..60.0, 70.0, &[], 0);
        assert_eq!(plan.pieces[..3], [Piece::Draw(0), Piece::Draw(1), Piece::Draw(2)]);
        // So is one far away, beyond the batch.
        let mut far = slots(&[Some(100.0); 40]);
        far[35].height = None;
        far[35].estimated = false;
        assert!(super::plan(&far, 0.0..100.0, 0.0, &[], 0).pieces.contains(&Piece::Draw(35)));
    }

    #[test]
    fn after_a_zoom_every_block_above_the_view_is_drawn_in_the_flow() {
        let s = slots(&[None; 30]);
        // Each counts as 10, so the view at 200 starts in block 20.
        let plan = plan_from(&s, 200.0..230.0, 0.0, &[], 0.0, 0, true);
        let drawn: Vec<usize> = plan.pieces.iter().filter_map(|p| if let Piece::Draw(i) = p { Some(*i) } else { None }).collect();
        assert_eq!(drawn, (0..=23).collect::<Vec<_>>());
        assert!(!plan.pieces.iter().any(|p| matches!(p, Piece::Float(..))));
        assert_eq!(anchor_at(&s, &[], 200.0), 20);
    }

    #[test]
    fn an_empty_view_still_finds_its_anchor() {
        let s = slots(&[Some(100.0); 4]);
        assert_eq!(anchor_at(&s, &[], 150.0), 1);
        // Above the sheet and past its end.
        assert_eq!(anchor_at(&s, &[], -40.0), 0);
        assert_eq!(anchor_at(&s, &[], 900.0), 3);
        assert_eq!(anchor_at(&[], &[], 0.0), 0);
        assert_eq!(plan(&[], 0.0..100.0, 0.0, &[], 0), Plan { pieces: vec![], more: false, cover: None });
    }

    #[test]
    fn the_anchor_is_found_in_the_sheet_as_last_frame_laid_it_out() {
        // Blocks 0 and 2 were measured out of the flow, counted as 10, and are 100 now.
        let s = slots(&[Some(100.0), Some(100.0), Some(100.0), Some(100.0)]);
        let floated = vec![(0, 10.0), (2, 10.0)];
        // Last frame: 0..10, 10..110, 110..120, 120..220.
        assert_eq!(anchor_at(&s, &floated, 5.0), 0);
        assert_eq!(anchor_at(&s, &floated, 50.0), 1);
        assert_eq!(anchor_at(&s, &floated, 115.0), 2);
        assert_eq!(anchor_at(&s, &floated, 150.0), 3);
        assert_eq!(settled_shift(&floated, &s, 3), 180.0);
    }

    #[test]
    fn a_far_caret_about_to_be_revealed_has_a_screen_drawn_around_it() {
        let s = slots(&[Some(100.0); 40]);
        let drawn = |far: f32| -> Vec<usize> {
            plan_from(&s, 0.0..150.0, 0.0, &[30], far, 0, false).pieces.iter().filter_map(|p| if let Piece::Draw(i) = p { Some(*i) } else { None }).collect()
        };
        // Blocks that touch a window's edge count as in it.
        assert_eq!(drawn(0.0), vec![0, 1, 29, 30, 31]);
        // A screen of 300 either way of block 30 (3000..3100).
        assert_eq!(drawn(300.0), (26..=34).fold(vec![0, 1], |mut v, i| { v.push(i); v }));
        // Its room starts at the first of them.
        assert_eq!(plan_from(&s, 0.0..150.0, 0.0, &[30], 300.0, 0, false).cover, Some(26));
        // A room that reaches the first block leaves nothing out above it.
        assert_eq!(plan_from(&s, 3000.0..3150.0, 0.0, &[1], 300.0, 0, false).cover, None);
        // A caret already within the view's room keeps the usual room.
        let near = plan_from(&s, 0.0..150.0, 100.0, &[2], 300.0, 0, false);
        assert!(!near.pieces.contains(&Piece::Draw(5)));
        assert_eq!(near.cover, None);
    }

    #[test]
    fn the_view_holds_still_as_floated_blocks_above_it_are_measured() {
        let mut s = slots(&[None, Some(50.0), None, None]);
        let floated = vec![(0, 10.0), (2, 10.0), (3, 10.0)];
        s[0].height = Some(30.0);
        s[3].height = Some(99.0); // Below the anchor.
        // Block 2 is not measured yet: it moves nothing.
        assert_eq!(settled_shift(&floated, &s, 3), 20.0);
    }

    #[test]
    fn fingerprints_follow_what_changes_a_height() {
        use std::collections::hash_map::DefaultHasher;
        let stamp = |p: &Paragraph, original: bool| {
            let mut h = DefaultHasher::new();
            hash_paragraph(&mut h, p, original);
            h.finish()
        };
        let p = Paragraph { id: "p".into(), text: "Hello".into(), ..Default::default() };
        let mut q = p.clone();
        q.text = "Hello!".into();
        assert_ne!(stamp(&p, false), stamp(&q, false));
        let mut spaced = p.clone();
        spaced.spacing_after_points = Some(20.0);
        assert_ne!(stamp(&p, false), stamp(&spaced, false));
        // Word's display-only looks: a border or a run's caps changes a height too.
        let mut bordered = p.clone();
        bordered.display.borders.bottom = Some(markie_office::model::Border {
            style: markie_office::model::BorderStyle::Single,
            width_points: 0.5,
            space_points: 1.0,
            color: None,
        });
        assert_ne!(stamp(&p, false), stamp(&bordered, false));
        let mut runs = p.clone();
        runs.runs = vec![Run {
            id: "r".into(),
            text: "Hello".into(),
            style: RunStyle::default(),
            resolved_style: None,
            can_edit: true,
            hyperlink_id: None,
            target: None,
            page_breaks: vec![],
            display: Default::default(),
        }];
        let mut caps = runs.clone();
        caps.runs[0].display.caps = true;
        assert_ne!(stamp(&runs, false), stamp(&caps, false));
        let mut original = p.clone();
        original.original_text = Some("Hi".into());
        original.original_runs = Some(vec![]);
        assert_eq!(stamp(&p, false), stamp(&original, false));
        assert_ne!(stamp(&original, false), stamp(&original, true));
    }
}
