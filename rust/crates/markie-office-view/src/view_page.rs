//! Page view: the document on real pages (ENG-9525), on lane M's sheet.
//!
//! Each block reports its height and where it may break (each line's or
//! row's bottom) when it is drawn or measured hidden; a block not measured
//! yet counts as an estimate. `pages::paginate` turns those into pages of
//! slices whenever one changes. Pages are exactly as tall as their paper, so
//! the sheet is a run of pages and gaps, and only the pages near the view,
//! the caret and the selection's anchor are built: every other page is a
//! spacer. A block split across pages is built once per page it reaches,
//! each copy clipped to its slice, with its own text layout and clip for
//! clicks and the caret.
//!
//! While estimates become heights the pages above the view may change; the
//! text at the view's top stays on the same pixels (`hold`), as Word's page
//! count settles while it paginates in the background. Once every block is
//! measured, the pages are those drawing every block gives.
//!
//! Lane Q's floating objects (view_float.rs) are drawn on the page that
//! holds their anchor block: against that page's corner, or below their
//! paragraph's top on it. The room an object keeps above its paragraph is
//! part of the block's flow here, drawn as a spacer above the block's copy;
//! the room explicit page breaks keep in Continuous view is not needed.
//!
//! Lane R's footnotes are set at the foot of the page whose line holds their
//! mark, under a short rule; endnotes stay after the body, at the end.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash as _, Hasher as _};
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use markie_office::docx::format_page_number;
use markie_office::model::{Block, BorderStyle, FloatTop, PageField, Paragraph, RichDocument, Section, Story, Table, TextPosition};

use super::float::Placed;
use super::{PageColors, WordView, rgb_hsla};
use crate::colors::parse_hex;
use crate::flow::FlowLayout;
use crate::layout::{self, BreakHint, PX_PER_POINT};
use crate::pages::{self, Flow, Foot, Geometry, Plan};
use crate::sheet::{self, Slot};

/// The screen's gap between pages.
pub(super) const PAGE_GAP: f32 = 24.0;
/// The surface's padding above the first page.
pub(super) const SURFACE_PAD: f32 = 30.0;
/// The footnote separator's line, as Word's separator paragraph is: a line
/// of 12-point text with a 2-inch rule in it.
const NOTE_SEPARATOR_POINTS: f32 = 14.0;
const NOTE_RULE_POINTS: f32 = 144.0;

/// A footnote set at the foot of its mark's page: the mark's paragraph and
/// byte, and the note's blocks on the sheet.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FootRef {
    pub paragraph: String,
    pub offset: usize,
    pub blocks: Range<usize>,
}

/// Where a copy of a block is clipped to its slice, set as it is laid out.
pub(super) type Clip = Rc<Cell<Option<Bounds<Pixels>>>>;

/// The rows a table's copy draws for one slice of it: the rows the slice
/// shows, after one spacer as tall as the rows above them were measured.
/// A long table split across pages then lays out a page of rows a page,
/// not the whole table on every page it reaches.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RowWindow {
    pub rows: Range<usize>,
    /// The bottom of the row above the first drawn, below the table's top.
    pub above: f32,
}

/// A section's page in pixels at the view's zoom.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Paper {
    pub width: f32,
    pub height: f32,
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
    /// How far the header's top and the footer's bottom sit from the edge.
    pub header: f32,
    pub footer: f32,
    /// Each column's width and the space after it.
    pub columns: Vec<(f32, f32)>,
    pub separator: bool,
}

impl Paper {
    pub fn body_width(&self) -> f32 {
        (self.width - self.left - self.right).max(1.0)
    }
}

/// What a block brings to pagination besides its height: its spacing and
/// Word's keep rules, and how an estimate splits into lines or rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Meta {
    pub flow: Flow,
    /// A line's height, for a paragraph's estimate.
    pub line: f32,
    /// A table's rows.
    pub rows: usize,
}

/// What collects where a block may break, as it is laid out: its
/// paragraph's text layout, or its table's row bottoms.
#[derive(Default)]
pub(super) struct Probe {
    pub paragraph: Option<String>,
    pub layout: RefCell<Option<FlowLayout>>,
    pub rows: RefCell<Vec<f32>>,
    /// The bytes of its footnotes' marks.
    pub marks: Vec<usize>,
    /// A table's: each line's top and bottom in its cells' paragraphs.
    pub lines: RefCell<Vec<(f32, f32)>>,
}

impl Probe {
    /// The breaks below a block whose top is `top`, in window coordinates.
    fn cuts(&self, top: Pixels) -> Option<Rc<[f32]>> {
        let top = f32::from(top);
        // Differences of window coordinates: rounded, so the same layout
        // scrolled elsewhere reports the same breaks.
        let near = |y: f32| ((y - top) * 64.0).round() / 64.0;
        let rows = self.rows.borrow();
        if !rows.is_empty() {
            let mut cuts: Vec<f32> = rows.iter().map(|&b| near(b)).collect();
            cuts.sort_by(f32::total_cmp);
            return Some(cuts.into());
        }
        let layout = self.layout.borrow();
        let cuts: Vec<f32> = layout.as_ref()?.line_bottoms().into_iter().map(|b| near(f32::from(b))).collect();
        (!cuts.is_empty()).then(|| cuts.into())
    }

    /// Where a table's rows may break inside them, below a table whose top
    /// is `top`: the ends of lines that no line in another cell crosses.
    fn splits(&self, top: Pixels) -> Option<Rc<[f32]>> {
        let lines = self.lines.borrow();
        if lines.is_empty() || self.rows.borrow().is_empty() {
            return None;
        }
        let top = f32::from(top);
        let near = |y: f32| ((y - top) * 64.0).round() / 64.0;
        // The parts of the table some line covers, merged.
        let mut spans: Vec<(f32, f32)> = lines.iter().map(|&(t, b)| (near(t), near(b))).collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut covered: Vec<(f32, f32)> = Vec::with_capacity(spans.len());
        for (t, b) in spans {
            match covered.last_mut() {
                Some(last) if t < last.1 - 0.5 => last.1 = last.1.max(b),
                _ => covered.push((t, b)),
            }
        }
        // A line's end inside none of them: the ends of the merged spans.
        let mut splits: Vec<f32> = covered.iter().map(|s| s.1).collect();
        splits.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        (!splits.is_empty()).then(|| splits.into())
    }

    /// Where the line holding each footnote mark ends, below a block whose top is `top`.
    fn marks(&self, top: Pixels) -> Option<Rc<[(usize, f32)]>> {
        if self.marks.is_empty() {
            return None;
        }
        let layout = self.layout.borrow();
        let layout = layout.as_ref()?;
        let top = f32::from(top);
        let marks: Vec<(usize, f32)> = self
            .marks
            .iter()
            .map(|&at| {
                let (point, height) = layout.caret(at);
                (at, ((f32::from(point.y + height) - top) * 64.0).round() / 64.0)
            })
            .collect();
        Some(marks.into())
    }
}

/// The Page view's state across frames.
#[derive(Default)]
pub(super) struct PageState {
    /// Each section's paper, and its pagination geometry.
    pub papers: Vec<Paper>,
    pub geometry: Vec<Geometry>,
    /// The pages, and where each starts on the sheet (the sheet's height last).
    pub plan: Rc<Plan>,
    pub tops: Vec<f32>,
    /// A height or a break moved since the plan was made.
    pub dirty: bool,
    /// The zoom the plan was made at.
    pub zoom: f32,
    /// The structural document version, splice sequence, and zoom the papers were read at.
    pub papers_for: Option<(u64, u64, u32)>,
    /// Where last frame drew each slice, as it was laid out.
    pub seen: Rc<RefCell<Seen>>,
}

/// Where a frame drew its slices, in window coordinates: the sheet's top,
/// and each slice's block, its offset in the block, top and height.
#[derive(Default)]
pub(super) struct Seen {
    pub sheet: Option<f32>,
    pub pieces: Vec<(usize, f32, f32, f32)>,
}

impl PageState {
    /// Where a point `offset` below a block's top sits on the sheet.
    pub fn sheet_y(&self, block: usize, offset: f32) -> Option<f32> {
        // A footnote, at its page's foot.
        let p = *self.plan.page_of.get(block)?;
        if let Some(page) = self.plan.pages.get(p)
            && let Some(&(_, y)) = page.notes.iter().find(|n| n.0 == block)
        {
            let paper = self.papers.get(page.section)?;
            return Some(self.tops[p] + paper.height - paper.bottom - page.foot + y + offset);
        }
        let (p, r, _, y) = self.plan.locate(block, offset)?;
        let page = &self.plan.pages[p];
        Some(self.tops[p] + self.papers.get(page.section)?.top + page.regions[r].top + y)
    }

    /// The block text at sheet height `y` belongs to, the point's offset
    /// below that block's top, and the point's own height on the sheet: the
    /// first slice that reaches below `y`.
    pub fn point_at(&self, y: f32) -> Option<(usize, f32, f32)> {
        let first = self.tops.partition_point(|&t| t <= y).saturating_sub(1);
        for (p, page) in self.plan.pages.iter().enumerate().skip(first) {
            let paper = self.papers.get(page.section)?;
            for region in &page.regions {
                for piece in region.columns.iter().flatten() {
                    let top = self.tops[p] + paper.top + region.top + piece.y + piece.header;
                    let bottom = top + piece.to - piece.from;
                    if bottom > y {
                        let offset = piece.from + (y - top).clamp(0.0, piece.to - piece.from);
                        return Some((piece.block, offset, top + offset - piece.from));
                    }
                }
            }
        }
        None
    }

    /// Each page's height on the sheet.
    fn page_height(&self, page: &pages::Page) -> f32 {
        self.papers.get(page.section).map_or(1.0, |p| p.height)
    }

    fn retop(&mut self) {
        let mut tops = Vec::with_capacity(self.plan.pages.len() + 1);
        let mut y = 0.0;
        for (n, page) in self.plan.pages.iter().enumerate() {
            if n > 0 {
                y += PAGE_GAP;
            }
            tops.push(y);
            y += self.page_height(page);
        }
        tops.push(y);
        self.tops = tops;
    }
}

/// The sections of `doc`, or one section of its page layout when it has none.
fn sections(doc: &RichDocument) -> Vec<Section> {
    if doc.pages.sections.is_empty() {
        vec![Section { end: doc.blocks.len(), layout: doc.page_layout, header_points: 36.0, footer_points: 36.0, ..Default::default() }]
    } else {
        doc.pages.sections.clone()
    }
}

/// Each section's paper and pagination geometry at `zoom`.
pub(super) fn papers(doc: &RichDocument, zoom: f32) -> (Vec<Paper>, Vec<Geometry>) {
    let scale = PX_PER_POINT * zoom;
    let mut papers = Vec::new();
    let mut geometry = Vec::new();
    for section in sections(doc) {
        let l = section.layout;
        // On whole pixels, as every laid-out height is: pages then sit where
        // their sizes add up to, and the text on them where it is drawn.
        let at = |points: f64| (points.abs() as f32 * scale).round();
        let (top, bottom, left, right) = (at(l.margin_top_points), at(l.margin_bottom_points), at(l.margin_left_points), at(l.margin_right_points));
        let (width, height) = (at(l.width_points), at(l.height_points));
        let body = (width - left - right).max(1.0);
        let c = &section.columns;
        let count = c.count.max(1) as usize;
        let columns: Vec<(f32, f32)> = if c.widths.len() == count && count > 1 {
            // Columns wider together than the body are narrowed to fit it.
            let total: f32 = c.widths.iter().map(|&(w, s)| (w + s) as f32 * scale).sum();
            let fit = if total > body { body / total } else { 1.0 };
            c.widths.iter().map(|&(w, s)| ((w as f32 * scale * fit).max(1.0), s as f32 * scale * fit)).collect()
        } else {
            let space = c.space_points as f32 * scale;
            let w = ((body - space * (count as f32 - 1.0)) / count as f32).max(1.0);
            (0..count).map(|n| (w, if n + 1 < count { space } else { 0.0 })).collect()
        };
        papers.push(Paper {
            width,
            height,
            top,
            bottom,
            left,
            right,
            header: at(section.header_points),
            footer: at(section.footer_points),
            columns,
            separator: c.separator && count > 1,
        });
        geometry.push(Geometry {
            end: section.end,
            width,
            height,
            body: (height - top - bottom).max(PX_PER_POINT * zoom * 12.0),
            columns: count,
            start: section.start,
            number_start: section.number_start,
            separator: (NOTE_SEPARATOR_POINTS * scale).round(),
        });
    }
    (papers, geometry)
}

/// A fingerprint of the papers' column widths, for the sheet's look key: a
/// block's height depends on the width of its column.
pub(super) fn papers_key(papers: &[Paper]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for paper in papers {
        for (w, _) in &paper.columns {
            w.to_bits().hash(&mut h);
        }
    }
    h.finish()
}

/// The section block `i` is in.
pub(super) fn section_of(geometry: &[Geometry], i: usize) -> usize {
    geometry.partition_point(|g| g.end <= i).min(geometry.len().saturating_sub(1))
}

/// A block's flow for pagination: its measured breaks, or an estimate's
/// evenly spaced lines or rows.
/// Block `i`'s flow with the room its objects keep above it (view_float.rs)
/// on top: the room is drawn above the block's copy, and nothing at its top
/// is dropped at a page's top.
fn with_room(mut flow: Flow, room: f32) -> Flow {
    if room > 0.0 {
        flow.height += room;
        flow.before = 0.0;
        for cut in flow.cuts.iter_mut().chain(flow.splits.iter_mut()) {
            *cut += room;
        }
    }
    flow
}

fn flow_of(slot: &Slot) -> Flow {
    let meta = slot.meta.as_deref().cloned().unwrap_or_default();
    let mut flow = meta.flow;
    flow.height = slot.size();
    flow.splits = slot.splits.as_deref().map(<[f32]>::to_vec).unwrap_or_default();
    flow.cuts = match &slot.cuts {
        Some(cuts) => cuts.to_vec(),
        None if flow.table => {
            let rows = meta.rows.max(1);
            (1..=rows).map(|k| flow.height * k as f32 / rows as f32).collect()
        }
        None if meta.line > 0.0 => {
            let text = (flow.height - flow.before - flow.after).max(0.0);
            let lines = (text / meta.line).round().max(1.0) as usize;
            (1..=lines).map(|k| flow.before + text * k as f32 / lines as f32).collect()
        }
        None => Vec::new(),
    };
    flow
}

impl WordView {
    /// What block `block` brings to pagination, at the view's zoom.
    /// `collapse` is the space the block above leaves, as it is drawn.
    pub(super) fn block_meta(&self, block: &Block, hint: BreakHint, collapse: f32) -> Meta {
        let scale = PX_PER_POINT * self.zoom;
        match block {
            Block::Paragraph(id) => {
                let Some(p) = self.editor.paragraph(id) else { return Meta::default() };
                let look = layout::paragraph_look(p);
                let pictures = self.sheet.pictures.contains_key(id);
                let size = layout::paragraph_size_points(p) as f32 * scale;
                let line = (size * look.line_multiple as f32).max(size * 1.15);
                let d = &p.display;
                // The space before as the paragraph pads it: Word's whole, or
                // in RTF and ODT what CSS leaves past the space above it. A
                // page's top drops exactly that, so its first line shows.
                let before = look.before_points as f32 * scale;
                let before = if look.word_lines { before } else { (before - collapse).max(0.0) };
                let flow = Flow {
                    before: if pictures { 0.0 } else { before },
                    after: f32::from(self.after_px(p)),
                    keep_next: d.keep_next,
                    keep_lines: d.keep_lines,
                    widows_allowed: d.widows_allowed,
                    break_before: d.page_break_before || hint.before,
                    break_after: hint.after,
                    ..Default::default()
                };
                Meta { flow, line: if self.shows_text(p) { line } else { 0.0 }, rows: 0 }
            }
            Block::Table(id) => {
                let Some(table) = self.editor.rich().tables.iter().find(|t| &t.id == id) else { return Meta::default() };
                let flow = Flow { table: true, header_rows: table.display.header_rows, ..Default::default() };
                Meta { flow, line: 0.0, rows: table.rows.len() }
            }
        }
    }

    /// Puts each footnote's room in the flow of the block holding its mark,
    /// at the bottom of the mark's line, and takes its blocks out of the body.
    fn add_footnotes(&self, flows: &mut [Flow]) {
        for f in &self.sheet.footnotes {
            let Some(&b) = self.sheet.block_of.get(&f.paragraph) else { continue };
            if b >= flows.len() || f.blocks.end > flows.len() || f.blocks.contains(&b) || flows[b].foot {
                continue;
            }
            let at = self.mark_at(b, f, &flows[b]);
            let height = flows[f.blocks.clone()].iter().map(|x| x.height).sum();
            for k in f.blocks.clone() {
                flows[k].foot = true;
            }
            flows[b].notes.push(Foot { at, blocks: f.blocks.clone(), height });
        }
    }

    /// Where the line holding footnote `f`'s mark ends below block `b`'s
    /// top, objects' room included: as measured, else the line as far down
    /// the paragraph as the mark is along its text, or its table row's bottom.
    fn mark_at(&self, b: usize, f: &FootRef, flow: &Flow) -> f32 {
        let at = match self.sheet.blocks.get(b) {
            Some(Block::Paragraph(id)) if *id == f.paragraph => {
                let measured = self.sheet.slots.get(b).and_then(|s| s.marks.as_ref()).and_then(|m| m.iter().find(|m| m.0 == f.offset).map(|m| m.1 + self.float_reserve(b)));
                measured.unwrap_or_else(|| {
                    let len = self.editor.paragraph(id).map_or(1, |p| p.text.len().max(1));
                    let k = (flow.cuts.len() as f32 * f.offset as f32 / len as f32) as usize;
                    flow.cuts.get(k.min(flow.cuts.len().saturating_sub(1))).copied().unwrap_or(flow.height)
                })
            }
            Some(Block::Table(id)) => {
                let table = self.editor.rich().tables.iter().find(|t| &t.id == id);
                table.and_then(|t| self.row_of(t, &f.paragraph, 0)).and_then(|r| flow.cuts.get(r).copied()).unwrap_or(flow.height)
            }
            _ => flow.height,
        };
        let first = flow.cuts.first().copied().unwrap_or(flow.height).min(flow.height);
        at.clamp(first, flow.height)
    }

    /// The row of `table` whose cells hold `paragraph`, in a nested table's cell or not.
    fn row_of(&self, table: &Table, paragraph: &str, depth: usize) -> Option<usize> {
        let doc = self.editor.rich();
        table.rows.iter().position(|row| {
            row.cells.iter().any(|cell| {
                cell.paragraph_ids.iter().any(|p| p == paragraph)
                    || (depth < super::MAX_TABLE_DEPTH
                        && cell.blocks.iter().any(|b| match b {
                            Block::Table(t) => doc.tables.iter().find(|x| &x.id == t).is_some_and(|x| self.row_of(x, paragraph, depth + 1).is_some()),
                            Block::Paragraph(_) => false,
                        }))
            })
        })
    }

    /// The rows of table block `i` a slice from `from` to `to` (in its flow,
    /// objects' room included) shows, once its rows are measured.
    fn row_window(&self, i: usize, from: f32, to: f32) -> Option<RowWindow> {
        let Some(Block::Table(id)) = self.sheet.blocks.get(i) else { return None };
        let slot = self.sheet.slots.get(i)?;
        let cuts = slot.cuts.as_ref().filter(|_| slot.height.is_some())?;
        let rows = self.editor.rich().tables.iter().find(|t| &t.id == id)?.rows.len();
        if cuts.len() != rows || rows == 0 {
            return None;
        }
        let room = self.float_reserve(i);
        let (from, to) = (from - room, to - room);
        // From the first row reaching below the slice's top to the one holding its foot.
        let end = (cuts.partition_point(|&c| c < to - 0.5) + 1).min(rows);
        let start = cuts.partition_point(|&c| c <= from + 0.5).min(end.saturating_sub(1));
        Some(RowWindow { rows: start..end, above: if start == 0 { 0.0 } else { cuts[start - 1] } })
    }

    /// The width block `i` is laid out at in Page view, in whichever column
    /// it lands: its section's narrowest column, so its breaks hold in every
    /// column and no copy runs past its column. Columns of unequal width
    /// wait on a layout per column width (lane R).
    pub(super) fn page_block_width(&self, i: usize) -> f32 {
        let s = section_of(&self.page.geometry, i);
        self.page.papers.get(s).and_then(|p| p.columns.iter().map(|c| c.0).reduce(f32::min)).unwrap_or(600.0)
    }

    /// The page holding a text position's line: where last frame drew it,
    /// else where its line or table row falls in its block's slices, else
    /// its block's first page.
    pub(super) fn position_page(&self, position: &TextPosition, last_sheet: Option<f32>) -> Option<usize> {
        let plan = &self.page.plan;
        let block = *self.sheet.block_of.get(position.paragraph_id.as_str())?;
        let first = *plan.page_of.get(block)?;
        let painted = self.painted.borrow();
        let copies = painted.get(&position.paragraph_id);
        // Drawn last frame in a copy that shows its line.
        if let (Some(copies), Some(sheet)) = (copies, last_sheet)
            && let Some(y) = copies.shown_caret(position.offset)
        {
            let y = f32::from(y) - sheet;
            let p = self.page.tops.partition_point(|&t| t <= y).saturating_sub(1);
            if p < plan.pages.len() {
                return Some(p);
            }
        }
        // A footnote sits whole at its page's foot.
        if plan.pages.get(first).is_some_and(|page| page.notes.iter().any(|n| n.0 == block)) {
            return Some(first);
        }
        let slot = self.sheet.slots.get(block)?;
        let cuts = slot.cuts.as_deref().unwrap_or(&[]);
        let room = self.float_reserve(block);
        // The top of its line or row, below the block's top.
        let line_top = |k: usize| if k == 0 { 0.0 } else { cuts.get(k - 1).copied().unwrap_or(0.0) };
        let offset = match self.sheet.blocks.get(block)? {
            Block::Paragraph(_) => {
                let k = match copies.and_then(|c| c.line_of(position.offset)).map(|l| l.0) {
                    Some(k) => k,
                    None => {
                        let len = self.editor.paragraph(&position.paragraph_id).map_or(1, |p| p.text.len().max(1));
                        cuts.len() * position.offset.min(len) / len
                    }
                };
                line_top(k)
            }
            Block::Table(id) => {
                let table = self.editor.rich().tables.iter().find(|t| &t.id == id)?;
                line_top(self.row_of(table, &position.paragraph_id, 0).unwrap_or(0))
            }
        };
        Some(plan.locate(block, room + offset + 1.0).map_or(first, |l| l.0))
    }

    /// Where the view stands in the pages, for a switch to Continuous view:
    /// the block at its top, how far down it as a share of its height, and
    /// how far below the view's top that point is.
    pub(super) fn page_switch_anchor(&self) -> Option<(usize, f32, f32)> {
        let view_top = -f32::from(self.scroll.offset().y) - SURFACE_PAD;
        let (block, offset, below) = self.page_anchor(None, view_top)?;
        let height = self.sheet.slots.get(block).map_or(0.0, Slot::size) + self.float_reserve(block);
        Some((block, if height > 0.0 { (offset / height).clamp(0.0, 1.0) } else { 0.0 }, below))
    }

    /// The point the view holds on while pages change under it, in the
    /// pages as last frame laid them out: the caret's block after a reveal,
    /// else the text at the view's top. Returns the block, the point's
    /// offset below its top, and how far below the view's top it sits.
    fn page_anchor(&self, revealed: Option<usize>, view_top: f32) -> Option<(usize, f32, f32)> {
        if self.page.plan.pages.is_empty() {
            return None;
        }
        // Where the slices were drawn, which a block drawn before it was
        // measured moves from where its page planned it.
        let seen = self.page.seen.borrow();
        let drawn: Vec<(usize, f32, f32, f32)> = match seen.sheet {
            Some(sheet) => seen.pieces.iter().map(|&(b, from, top, height)| (b, from, top - sheet, height)).collect(),
            None => Vec::new(),
        };
        if let Some(block) = revealed {
            let top = drawn.iter().find(|p| p.0 == block && p.1 <= 0.5).map(|p| p.2).or_else(|| self.page.sheet_y(block, 0.0))?;
            return Some((block, 0.0, top - view_top));
        }
        let at = drawn.iter().filter(|p| p.2 + p.3 > view_top).min_by(|a, b| a.2.total_cmp(&b.2));
        if let Some(&(block, from, top, height)) = at {
            let into = (view_top - top).clamp(0.0, height);
            return Some((block, from + into, top + into - view_top));
        }
        let (block, offset, y) = self.page.point_at(view_top)?;
        Some((block, offset, y - view_top))
    }

    /// Builds the sheet in Page view (ENG-9525). See the module's notes.
    pub(super) fn render_pages(&mut self, colors: &PageColors, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.reveal_cover.set(None);
        let view_top = -f32::from(self.scroll.offset().y) - SURFACE_PAD;
        let revealed = self.revealed.take();
        // Where the view stands, before anything moves: in last frame's
        // pages, or in the continuous column a view switch came from.
        let was_page = self.sheet.look.is_some_and(|(_, mode, _)| mode == super::ViewMode::Page);
        let old_zoom = self.page.zoom;
        let anchor = if was_page {
            self.page_anchor(revealed, view_top)
        } else if !self.sheet.slots.is_empty() {
            let top = -f32::from(self.scroll.offset().y) - (SURFACE_PAD + 32.0 * self.sheet.look.map_or(self.zoom, |(z, _, _)| f32::from_bits(z)));
            let block = sheet::anchor_at(&self.sheet.slots, &self.sheet.floated, top);
            let block_top = sheet::tops(&self.sheet.slots)[block];
            Some((block, 0.0, block_top - top))
        } else {
            None
        };
        let doc_was = self.sheet.doc;
        let was_page_or_sheet = self.sheet.look.is_some();
        let synced = self.sync_sheet(window);
        let objects = self.page_floats();
        let doc_changed = doc_was != self.sheet.doc;
        if synced.changed || synced.measured {
            self.page.dirty = true;
        }
        let repaged = self.page.dirty;
        if self.page.dirty {
            let mut flows: Vec<Flow> = self.sheet.slots.iter().enumerate().map(|(i, slot)| with_room(flow_of(slot), self.float_reserve(i))).collect();
            self.add_footnotes(&mut flows);
            self.page.plan = Rc::new(pages::paginate(&flows, &self.page.geometry));
            self.page.retop();
            self.page.dirty = false;
        }
        // Hold the view on its point: the same text at the same height on screen.
        if let Some((block, offset, below)) = anchor.filter(|_| repaged && (!doc_changed || !was_page)) {
            let offset = if was_page && old_zoom > 0.0 { offset * self.zoom / old_zoom } else { offset };
            if let Some(y) = self.page.sheet_y(block, offset) {
                let wanted = -(y - below + SURFACE_PAD);
                let mut position = self.scroll.offset();
                if (f32::from(position.y) - wanted).abs() > 0.01 {
                    position.y = px(wanted.min(0.0));
                    self.scroll.set_offset(position);
                }
            }
        }
        self.page.zoom = self.zoom;
        // Where last frame drew the sheet, for finding the caret's page in its copies.
        let last_sheet = self.page.seen.borrow().sheet;
        *self.page.seen.borrow_mut() = Seen::default();
        self.sheet.floated.clear();
        self.sheet.caret = self.sheet.block_of.get(self.editor.focus.paragraph_id.as_str()).copied();
        self.sheet.cover = None;

        // Which pages to build: those near the view, the caret's and the anchor's.
        let plan = self.page.plan.clone();
        let bounds = self.scroll.bounds();
        let height = if bounds.size.height > px(0.) { f32::from(bounds.size.height) } else { f32::from(window.viewport_size().height) };
        let top = -f32::from(self.scroll.offset().y) - SURFACE_PAD;
        let spare = (height * 0.5).max(200.0);
        if objects {
            self.place_page_floats();
            self.sheet.floats.view = Some((top..top + height, spare));
        }
        let mut drawn = vec![false; plan.pages.len()];
        let tops = &self.page.tops;
        for (p, flag) in drawn.iter_mut().enumerate() {
            *flag = tops[p + 1] >= top - spare && tops[p] <= top + height + spare;
        }
        // The caret's page and the selection anchor's: their copies answer
        // the caret and the input method. Not every page their block
        // reaches: a long table's would be the whole document.
        for position in [&self.editor.focus, &self.editor.anchor] {
            if let Some(p) = self.position_page(position, last_sheet) {
                drawn[p] = true;
            }
        }
        #[cfg(test)]
        if self.draw_all {
            drawn.iter_mut().for_each(|d| *d = true);
        }

        // Blocks not measured yet, off the built pages, measured hidden a batch a frame.
        let mut on_drawn = vec![false; self.sheet.slots.len()];
        for page in plan.pages.iter().zip(&drawn).filter(|(_, d)| **d).map(|(page, _)| page) {
            for block in page.pieces().map(|x| x.block).chain(page.notes.iter().map(|n| n.0)) {
                on_drawn[block] = true;
            }
        }
        // After a zoom, a view switch or a paper change every height is an
        // estimate: every block on or above the view is measured this frame,
        // so the next frame's pages there are exact, as lane M lays out the
        // blocks above the view in Continuous view.
        let view_end = (0..plan.pages.len()).rev().find(|&p| tops[p] <= top + height).unwrap_or(0);
        let relayout = synced.look_changed && was_page_or_sheet;
        let mut budget = sheet::MEASURE_PER_FRAME;
        let mut hidden = Vec::new();
        for i in (0..self.sheet.slots.len()).filter(|&i| self.sheet.slots[i].height.is_none() && !on_drawn[i]) {
            if relayout && plan.page_of.get(i).is_some_and(|&p| p <= view_end) {
                hidden.push(i);
            } else if budget > 0 {
                budget -= 1;
                hidden.push(i);
            }
        }
        // Whatever is measured this frame moves the pages next frame.
        if self.sheet.slots.iter().any(|s| s.height.is_none()) {
            window.request_animation_frame();
        }

        let mut reported = vec![false; self.sheet.slots.len()];
        let mut built = 0usize;
        let mut children: Vec<AnyElement> = Vec::new();
        let mut p = 0;
        while p < plan.pages.len() {
            if drawn[p] {
                built += plan.pages[p].pieces().count();
                children.push(self.page_element(p, &plan.pages[p], &plan, &mut reported, colors, window, cx));
                p += 1;
                continue;
            }
            // A run of pages off the view is one spacer, so a frame lays
            // out a few elements however long the document is.
            let start = p;
            let mut width: f32 = 1.0;
            while p < plan.pages.len() && !drawn[p] {
                width = width.max(self.page.papers.get(plan.pages[p].section).map_or(1.0, |x| x.width));
                p += 1;
            }
            let bottom = self.page.tops[p - 1] + self.page.page_height(&plan.pages[p - 1]);
            children.push(div().flex_none().w(px(width)).h(px(bottom - self.page.tops[start])).into_any_element());
        }
        let seen = self.page.seen.clone();
        let sheet_top = canvas(move |bounds, _, _| seen.borrow_mut().sheet = Some(f32::from(bounds.top())), |_, _, _, _| {});
        #[cfg(test)]
        {
            self.most_drawn = self.most_drawn.max(built + hidden.len());
        }
        let _ = built;
        let floating: Vec<AnyElement> = hidden
            .iter()
            .map(|&i| {
                let width = self.page_block_width(i);
                self.measuring.set(true);
                let element = self.block_copy(i, None, true, None, colors, window, cx);
                self.measuring.set(false);
                div().absolute().top_0().left_0().w(px(width)).invisible().child(element).into_any_element()
            })
            .collect();
        v_flex()
            .w_full()
            .relative()
            .items_center()
            .gap(px(PAGE_GAP))
            .children(children)
            .children(floating)
            .child(sheet_top.absolute().top_0().left_0().size_full())
            .into_any_element()
    }

    /// Block `i` built for one page: `clip` is the slice's clip when it is
    /// split, and `report` attaches its height and breaks for the next frame.
    #[allow(clippy::too_many_arguments)]
    fn block_copy(&self, i: usize, clip: Option<Clip>, report: bool, rows: Option<RowWindow>, colors: &PageColors, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // The sheet's blocks: the document's, then its notes' paragraphs (lane R).
        let Some(block) = self.sheet.blocks.get(i) else { return div().into_any_element() };
        let probe = report.then(|| {
            Rc::new(Probe {
                paragraph: if let Block::Paragraph(id) = block { Some(id.clone()) } else { None },
                marks: self.sheet.marks.get(&i).cloned().unwrap_or_default(),
                ..Default::default()
            })
        });
        let collapse = self.sheet.collapse.get(i).copied().unwrap_or(px(0.));
        *self.clip.borrow_mut() = clip;
        *self.probe.borrow_mut() = probe.clone();
        // A table's cells report their lines, for breaking inside a row.
        *self.cell_lines.borrow_mut() = probe.clone().filter(|_| matches!(block, Block::Table(_)));
        *self.rows_window.borrow_mut() = rows;
        let (element, _) = self.block_element(block, BreakHint::default(), collapse, colors, window, cx);
        *self.clip.borrow_mut() = None;
        *self.probe.borrow_mut() = None;
        *self.cell_lines.borrow_mut() = None;
        *self.rows_window.borrow_mut() = None;
        let wrapper = div().relative().w_full().flex_none().child(element);
        let copy = match probe {
            Some(probe) => {
                let measured = self.measured.clone();
                let report = canvas(
                    move |bounds, _, _| {
                        let cuts = probe.cuts(bounds.top());
                        let marks = probe.marks(bounds.top());
                        let splits = probe.splits(bounds.top());
                        measured.borrow_mut().blocks.push((i, f32::from(bounds.size.width), f32::from(bounds.size.height), cuts, marks, splits));
                    },
                    |_, _, _, _| {},
                );
                wrapper.child(report.absolute().top_0().left_0().size_full()).into_any_element()
            }
            None => wrapper.into_any_element(),
        };
        // The room its objects keep above it, outside the height it reports.
        let room = self.float_reserve(i);
        if room > 0.0 {
            return v_flex().w_full().flex_none().child(div().flex_none().h(px(room))).child(copy).into_any_element();
        }
        copy
    }

    /// Each object's box this frame, on the page that holds its anchor
    /// block: x from the body's left edge, as Continuous view measures it,
    /// and y down the pages (`PageState::tops`). An object placed against
    /// the page is measured from that page's corner, on its section's paper.
    fn place_page_floats(&mut self) {
        let doc = self.editor.rich();
        let scale = PX_PER_POINT * self.zoom;
        let plan = &self.page.plan;
        let mut placed = Vec::with_capacity(doc.floats.len());
        let mut inline_at: HashMap<usize, f32> = HashMap::new();
        for (index, float) in doc.floats.iter().enumerate() {
            let Some(b) = self.sheet.floats.anchors.get(index).copied().flatten() else { continue };
            let Some(&p) = plan.page_of.get(b) else { continue };
            let Some(page) = plan.pages.get(p) else { continue };
            let Some(paper) = self.page.papers.get(page.section) else { continue };
            // The anchor block's first slice on that page: its column and its top.
            let Some((region, c, piece)) = page.regions.iter().find_map(|r| {
                r.columns.iter().enumerate().find_map(|(c, pieces)| pieces.iter().find(|x| x.block == b).map(|x| (r, c, x)))
            }) else {
                continue;
            };
            let columns = &self.page.papers.get(region.section).unwrap_or(paper).columns;
            let column_x: f32 = columns.iter().take(c).map(|(w, gap)| w + gap).sum();
            let column_width = columns.get(c).map_or(paper.body_width(), |x| x.0);
            let block_top = paper.top + region.top + piece.y + piece.header - piece.from;
            let (w, h) = (float.width_points as f32 * scale, float.height_points as f32 * scale);
            let x = if float.inline {
                let at = inline_at.entry(b).or_insert_with(|| column_x + self.inline_start(b, column_width));
                let x = *at;
                *at += w;
                x
            } else {
                float.left_points as f32 * scale - paper.left
            };
            let y = match float.top {
                _ if float.inline => block_top,
                FloatTop::Page(y) => y as f32 * scale,
                FloatTop::Paragraph(dy) => block_top + dy as f32 * scale,
            };
            placed.push(Placed { index, x, y: self.page.tops[p] + y, w, h });
        }
        let floats = &mut self.sheet.floats;
        floats.placed = placed;
        // Pages replace the room explicit breaks keep: only the room above paragraphs is left.
        floats.extra = floats.reserve.clone();
    }

    /// Page `p`'s objects behind its text and over it, in the file's order.
    fn page_floats_layers(&self, p: usize, paper: &Paper, colors: &PageColors, window: &Window, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let floats = &self.sheet.floats;
        let doc = self.editor.rich();
        let plan = &self.page.plan;
        let mut shown: Vec<&Placed> = floats
            .placed
            .iter()
            .filter(|x| floats.anchors.get(x.index).copied().flatten().and_then(|b| plan.page_of.get(b)) == Some(&p))
            .collect();
        shown.sort_by_key(|x| {
            let float = &doc.floats[x.index];
            (!float.behind_text, float.z_order, x.index)
        });
        let scale = PX_PER_POINT * self.zoom;
        let top = self.page.tops.get(p).copied().unwrap_or(0.0);
        let (mut behind, mut front) = (Vec::new(), Vec::new());
        for (rank, placed) in shown.iter().enumerate() {
            let float = &doc.floats[placed.index];
            // Text on an object judges its colors against what is painted under it.
            let element = self.float_element(float, placed, &shown[..rank], colors, scale, window, cx);
            let element = div().absolute().left(px(paper.left + placed.x)).top(px(placed.y - top)).w(px(placed.w)).h(px(placed.h)).child(element).into_any_element();
            if float.behind_text { behind.push(element) } else { front.push(element) }
        }
        (behind, front)
    }

    /// One slice of a block, with a table's repeated header rows above it.
    fn piece_element(&self, piece: &pages::Piece, last: bool, report: bool, colors: &PageColors, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // Where the slice is drawn, for holding the view still next frame.
        let seen = self.page.seen.clone();
        let (block, from, header) = (piece.block, piece.from, piece.header);
        let recorder = canvas(
            move |bounds, _, _| {
                let height = f32::from(bounds.size.height) - header;
                seen.borrow_mut().pieces.push((block, from, f32::from(bounds.top()) + header, height));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let element = self.slice_element(piece, last, report, colors, window, cx);
        div().relative().w_full().flex_none().child(element).child(recorder).into_any_element()
    }

    fn slice_element(&self, piece: &pages::Piece, last: bool, report: bool, colors: &PageColors, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if piece.from <= 0.0 && last && piece.header <= 0.0 {
            return self.block_copy(piece.block, None, report, None, colors, window, cx);
        }
        let header = (piece.header > 0.0).then(|| {
            let clip: Clip = Rc::new(Cell::new(None));
            let copy = self.block_copy(piece.block, Some(clip.clone()), false, self.row_window(piece.block, 0.0, piece.header), colors, window, cx);
            clipped(copy, clip, 0.0, Some(piece.header))
        });
        let clip: Clip = Rc::new(Cell::new(None));
        // The copy that reports the table's heights draws every row; the
        // rest draw the rows their slice shows. A table measured already
        // keeps its heights until its content or the look changes, so it
        // reports nothing and every copy draws only its rows.
        let window_rows = self.row_window(piece.block, piece.from, piece.to);
        let report = report && !(window_rows.is_some() && self.sheet.slots.get(piece.block).is_some_and(|s| s.height.is_some()));
        let rows = if report { None } else { window_rows };
        let copy = self.block_copy(piece.block, Some(clip.clone()), report, rows, colors, window, cx);
        let body = clipped(copy, clip, piece.from, (!last).then_some(piece.to - piece.from));
        v_flex().w_full().flex_none().children(header).child(body).into_any_element()
    }

    /// Page `p`: paper, page borders, header, body and footer.
    #[allow(clippy::too_many_arguments)]
    fn page_element(&self, p: usize, page: &pages::Page, plan: &Plan, reported: &mut [bool], colors: &PageColors, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(paper) = self.page.papers.get(page.section).cloned() else { return div().into_any_element() };
        let doc = self.editor.rich();
        let section = doc.pages.sections.get(page.section);
        let paper_color = doc.pages.color.as_deref().and_then(parse_hex).filter(|_| self.paper == super::PaperTone::Light).map(rgb_hsla);
        let body_width = paper.body_width();
        let mut regions: Vec<AnyElement> = Vec::with_capacity(page.regions.len());
        for region in &page.regions {
            let columns = self.page.papers.get(region.section).map_or_else(|| paper.columns.clone(), |p| p.columns.clone());
            let separator = self.page.papers.get(region.section).is_some_and(|p| p.separator);
            let mut column_elements: Vec<AnyElement> = Vec::with_capacity(region.columns.len());
            for (c, pieces) in region.columns.iter().enumerate() {
                let (width, _) = columns.get(c).copied().unwrap_or((body_width, 0.0));
                let gap = c.checked_sub(1).and_then(|c| columns.get(c)).map_or(0.0, |x| x.1);
                let mut elements = Vec::with_capacity(pieces.len());
                for piece in pieces {
                    let last = piece.to >= self.sheet.slots.get(piece.block).map_or(0.0, Slot::size) + self.float_reserve(piece.block) - 0.01;
                    let report = !reported[piece.block];
                    reported[piece.block] = true;
                    // At the width its breaks were measured at, in every
                    // column: a copy wrapped at another width would put other
                    // lines in the slice.
                    let at = self.page_block_width(piece.block);
                    let element = self.piece_element(piece, last, report, colors, window, cx);
                    elements.push(div().flex_none().w(px(at)).min_w(px(at)).child(element).into_any_element());
                }
                // Word's line between columns sits in the middle of the gap, as tall as the region.
                let line = (c > 0 && separator).then(|| div().absolute().top_0().bottom_0().left(px(-gap / 2.0)).w(px(1.0)).bg(colors.text));
                // A set minimum width: otherwise the row measures each column's
                // narrowest width, laying out every paragraph unwrapped each frame.
                let column = v_flex().relative().flex_none().w(px(width)).min_w(px(width)).when(c > 0, |d| d.ml(px(gap))).children(line).children(elements);
                column_elements.push(column.into_any_element());
            }
            regions.push(h_flex().w_full().map(|d| if separator { d.items_stretch() } else { d.items_start() }).children(column_elements).into_any_element());
        }
        let story = |footer: bool| -> Option<AnyElement> {
            let story = doc.pages.stories.get(page_story(doc, page, footer)?)?;
            Some(self.story_element(story, &|field| field_text(doc, plan, page, field), colors))
        };
        let header = story(false);
        let footer = story(true);
        // The footnotes marked on the page, at its foot under their separator.
        let foot = (!page.notes.is_empty()).then(|| {
            let width = page.notes.first().map_or(body_width, |&(b, _)| self.page_block_width(b));
            let separator = self.page.geometry.get(page.section).map_or(0.0, |g| g.separator);
            let mut notes = Vec::with_capacity(page.notes.len());
            for &(b, _) in &page.notes {
                let report = !reported[b];
                reported[b] = true;
                notes.push(self.block_copy(b, None, report, None, colors, window, cx));
            }
            let scale = PX_PER_POINT * self.zoom;
            let rule = div().w(px((NOTE_RULE_POINTS * scale).min(width))).h(px((0.5 * scale).max(1.0))).bg(colors.text);
            v_flex()
                .absolute()
                .top(px(paper.height - paper.bottom - page.foot))
                .left(px(paper.left))
                .w(px(width))
                .child(div().w_full().flex_none().h(px(separator)).flex().items_center().child(rule))
                .children(notes)
        });
        let borders = section.and_then(|s| s.borders.as_ref()).filter(|b| (!b.first_only || page.first) && (!b.not_first || !page.first)).map(|b| {
            let scale = PX_PER_POINT * self.zoom;
            let edges = [b.borders.top.as_ref(), b.borders.right.as_ref(), b.borders.bottom.as_ref(), b.borders.left.as_ref()];
            // Each edge's space is from the page's edge, or from the text.
            let inset = |n: usize, border: &markie_office::model::Border| {
                let space = border.space_points as f32 * scale;
                if b.from_text {
                    [paper.top, paper.right, paper.bottom, paper.left][n] - space
                } else {
                    space
                }
            };
            let at: Vec<f32> = (0..4).map(|n| edges[n].map_or(0.0, |e| inset(n, e))).collect();
            let mut lines = Vec::new();
            for (n, edge) in edges.iter().enumerate() {
                let Some(edge) = edge else { continue };
                let w = (edge.width_points as f32 * scale).max(1.0);
                let color = edge.color.as_deref().and_then(parse_hex).map(rgb_hsla).unwrap_or(colors.text);
                let line = div().absolute().border_color(color);
                let line = match n {
                    0 => line.top(px(at[0])).left(px(at[3])).right(px(at[1])).h(px(w)),
                    1 => line.right(px(at[1])).top(px(at[0])).bottom(px(at[2])).w(px(w)),
                    2 => line.bottom(px(at[2])).left(px(at[3])).right(px(at[1])).h(px(w)),
                    _ => line.left(px(at[3])).top(px(at[0])).bottom(px(at[2])).w(px(w)),
                };
                let line = match (edge.style, n % 2 == 0) {
                    (BorderStyle::Double, true) => line.border_t(px(w / 3.0)).border_b(px(w / 3.0)),
                    (BorderStyle::Double, false) => line.border_l(px(w / 3.0)).border_r(px(w / 3.0)),
                    (BorderStyle::Dashed | BorderStyle::Dotted, true) => line.border_t(px(w)).border_dashed(),
                    (BorderStyle::Dashed | BorderStyle::Dotted, false) => line.border_l(px(w)).border_dashed(),
                    _ => line.bg(color),
                };
                lines.push(line.into_any_element());
            }
            lines
        });
        let (behind, front) = self.page_floats_layers(p, &paper, colors, window, cx);
        let watermark = page_watermark(doc, page);
        div()
            .id(("word-page", p))
            .relative()
            .flex_none()
            .w(px(paper.width))
            .h(px(paper.height))
            .overflow_hidden()
            .bg(paper_color.unwrap_or(colors.paper))
            .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.133), offset: point(px(0.), px(1.)), blur_radius: px(7.), spread_radius: px(0.), inset: false }])
            .child(div().absolute().top_0().left_0().size_full().border_1().border_color(theme.border))
            .children(borders.into_iter().flatten())
            .children(watermark.map(|w| self.watermark_element(&w, &paper, colors)))
            .children(behind)
            .children(header.map(|h| div().absolute().top(px(paper.header)).left(px(paper.left)).w(px(body_width)).child(h)))
            .child(v_flex().absolute().top(px(paper.top)).left(px(paper.left)).w(px(body_width)).children(regions))
            .children(foot)
            .children(footer.map(|f| div().absolute().bottom(px(paper.footer)).left(px(paper.left)).w(px(body_width)).child(f)))
            .children(front)
            .into_any_element()
    }

    /// A header's or footer's blocks, display only, with its page fields' values.
    fn story_element(&self, story: &Story, values: &dyn Fn(PageField) -> String, colors: &PageColors) -> AnyElement {
        let shown = Rc::new(shown_story(story, values));
        *self.story.borrow_mut() = Some(shown.clone());
        // Display only: never on the page for clicks, carets or the input method.
        let was = self.measuring.replace(true);
        let mut previous = px(0.);
        let mut children = Vec::with_capacity(story.blocks.len());
        for block in &story.blocks {
            match block {
                Block::Paragraph(id) => {
                    if let Some(p) = shown.get(id) {
                        children.push(self.paragraph_element(p, colors, previous));
                        previous = self.after_px(p);
                    }
                }
                Block::Table(id) => {
                    if let Some(table) = story.tables.iter().find(|t| &t.id == id) {
                        children.push(self.word_table(table, colors));
                        previous = px(0.);
                    }
                }
            }
        }
        self.measuring.set(was);
        *self.story.borrow_mut() = None;
        v_flex().w_full().children(children).into_any_element()
    }

    /// The probe for a table's rows, taken so a table nested in a cell does not report its own.
    pub(super) fn take_row_probe(&self) -> Option<Rc<Probe>> {
        let mut probe = self.probe.borrow_mut();
        if probe.as_ref().is_some_and(|p| p.paragraph.is_none()) { probe.take() } else { None }
    }

    /// Word's text watermark: large, pale and turned, centred on the page.
    fn watermark_element(&self, mark: &markie_office::model::Watermark, paper: &Paper, colors: &PageColors) -> AnyElement {
        let scale = PX_PER_POINT * self.zoom;
        let (w, h) = ((mark.width_points as f32 * scale).max(1.0), (mark.height_points as f32 * scale).max(1.0));
        let color = mark.color.as_deref().and_then(parse_hex).map(rgb_hsla).unwrap_or(colors.muted);
        let color = color.opacity(mark.opacity as f32);
        let family: SharedString = mark
            .font_family
            .as_deref()
            .and_then(|n| markie_core::fonts::office_native_family(n, self.embedded_fonts.get(&n.trim().to_lowercase()).map(String::as_str)))
            .unwrap_or_else(|| layout::DEFAULT_FONT.to_string())
            .into();
        // The text fills the shape's width, as Word's fitted text path does.
        let chars = mark.text.chars().count().max(1) as f32;
        let size = (w / chars * 1.6).min(h);
        div()
            .absolute()
            .left(px((paper.width - w) / 2.0))
            .top(px((paper.height - h) / 2.0))
            .w(px(w))
            .h(px(h))
            .flex()
            .items_center()
            .justify_center()
            .font_family(family)
            .text_size(px(size))
            .line_height(px(size))
            .text_color(color)
            .child(mark.text.clone())
            .into_any_element()
    }
}

/// The header or footer a page shows: its section's first-page one on the
/// section's first page when it has a title page, an even page's when the
/// document has odd and even ones, else the default. `None` is none at all.
pub(super) fn page_story(doc: &RichDocument, page: &pages::Page, footer: bool) -> Option<usize> {
    let section = doc.pages.sections.get(page.section)?;
    let set = if footer { &section.footers } else { &section.headers };
    if page.first && section.title_page {
        set.first
    } else if doc.pages.even_and_odd && page.number.is_multiple_of(2) {
        set.even
    } else {
        set.default
    }
}

/// The watermark of the header `page` shows: a title page whose own header
/// has none shows none, though its section's other headers do.
pub(super) fn page_watermark(doc: &RichDocument, page: &pages::Page) -> Option<markie_office::model::Watermark> {
    doc.pages.stories.get(page_story(doc, page, false)?)?.watermark.clone()
}

/// A page field's text on `page`: its number, the document's page count or
/// its section's, each in its section's number format as LibreOffice shows
/// them (an appendix numbered i, ii reads "page i of ii").
pub(super) fn field_text(doc: &RichDocument, plan: &Plan, page: &pages::Page, field: PageField) -> String {
    let format = doc.pages.sections.get(page.section).and_then(|s| s.number_format.as_deref());
    let value = match field {
        PageField::Page => page.number,
        PageField::NumPages => plan.pages.len() as u32,
        PageField::SectionPages => plan.section_pages.get(page.section).copied().unwrap_or(0) as u32,
    };
    format_page_number(value, format)
}

/// A header's or footer's paragraphs as a page shows them: each page field's
/// run holds its value there.
pub(super) fn shown_story(story: &Story, values: &dyn Fn(PageField) -> String) -> HashMap<String, Paragraph> {
    let mut shown = HashMap::with_capacity(story.paragraphs.len());
    for paragraph in &story.paragraphs {
        let mut paragraph = paragraph.clone();
        let mut changed = false;
        for run in &mut paragraph.runs {
            if let Some((_, field)) = story.fields.iter().find(|(id, _)| *id == run.id) {
                run.text = values(*field);
                changed = true;
            }
        }
        if changed {
            paragraph.text = paragraph.runs.iter().map(|r| r.text.as_str()).collect();
        }
        shown.insert(paragraph.id.clone(), paragraph);
    }
    shown
}

/// Reports a table cell paragraph's lines to the table's probe as they are laid out.
pub(super) fn line_probe(probe: &Rc<Probe>, layout: FlowLayout) -> AnyElement {
    let probe = probe.clone();
    canvas(
        move |bounds, _, _| {
            let mut top = f32::from(bounds.top());
            let mut lines = probe.lines.borrow_mut();
            for bottom in layout.line_bottoms() {
                let bottom = f32::from(bottom);
                lines.push((top, bottom));
                top = bottom;
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// Reports a table row's bottom to the block's probe as it is laid out.
pub(super) fn row_probe(probe: &Rc<Probe>) -> AnyElement {
    let probe = probe.clone();
    canvas(move |bounds, _, _| probe.rows.borrow_mut().push(f32::from(bounds.bottom())), |_, _, _, _| {}).absolute().top_0().left_0().size_full().into_any_element()
}

/// `element` clipped to its slice from `from` down, `height` tall or to its end.
fn clipped(element: AnyElement, clip: Clip, from: f32, height: Option<f32>) -> AnyElement {
    let recorder = canvas(move |bounds, _, _| clip.set(Some(bounds)), |_, _, _, _| {});
    v_flex()
        .relative()
        .w_full()
        .flex_none()
        .overflow_hidden()
        .when_some(height, |d, h| d.h(px(h)))
        .child(div().w_full().flex_none().mt(px(-from)).child(element))
        .child(recorder.absolute().top_0().left_0().size_full())
        .into_any_element()
}
