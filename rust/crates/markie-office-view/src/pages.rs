//! Where the Word view's pages break (ENG-9525).
//!
//! A pure function of each block's height and the places it may break: it
//! knows nothing of fonts or layout, so it runs again over the whole
//! document whenever a height changes. Everything is in pixels at the
//! view's zoom.
//!
//! Word's rules: widow and orphan control (on unless a paragraph turns it
//! off), keep lines together, keep with next, page break before, explicit
//! page breaks, space before dropped at the top of a page or column that a
//! natural break started, space after allowed to hang past the bottom, a
//! table's header rows repeated on each page it reaches, columns filled in
//! turn, a continuous section break balancing the columns above it, and odd
//! and even section starts adding a blank page when the number is wrong.
//!
//! Footnotes sit at the foot of the page that holds the line with their
//! mark, under a separator: the page's body ends above them, and a line
//! whose note does not fit moves to the next page with it.

use std::ops::Range;

use markie_office::model::SectionStart;

/// Room for rounding: heights land on the device-pixel grid.
const EPS: f32 = 0.5;
/// The least room a table row taller than a page is split into.
const SPLIT_ROOM: f32 = 8.0;

/// One block as pagination sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flow {
    /// The block's whole height, its space before and after included.
    pub height: f32,
    /// Space at the block's top, dropped at the top of a page after a natural break.
    pub before: f32,
    /// Space at the block's bottom, which may hang past the page's bottom.
    pub after: f32,
    /// Where the block may break, as distances from its top, ascending: each
    /// line's bottom in a paragraph, each row's bottom in a table. Empty: the
    /// block never breaks.
    pub cuts: Vec<f32>,
    /// A table's places inside its rows where a row taller than a page may
    /// break, as Word lets a row break across pages: the ends of lines that
    /// no line in another cell crosses, ascending.
    pub splits: Vec<f32>,
    pub table: bool,
    /// Rows at the table's top repeated on each page (the first cuts).
    pub header_rows: usize,
    pub keep_next: bool,
    pub keep_lines: bool,
    /// Widow and orphan control is off: one line may sit alone.
    pub widows_allowed: bool,
    /// The block starts a page.
    pub break_before: bool,
    /// The next block starts a page.
    pub break_after: bool,
    /// The footnotes marked in the block, in order.
    pub notes: Vec<Foot>,
    /// A footnote's block: set at the foot of its mark's page, not in the body.
    pub foot: bool,
}

/// A footnote marked in a block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Foot {
    /// The bottom of the mark's line, as a distance from the block's top.
    pub at: f32,
    /// The note's blocks, and their height together.
    pub blocks: Range<usize>,
    pub height: f32,
}

/// A section's pages, in pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Geometry {
    /// The block after the section's last.
    pub end: usize,
    pub width: f32,
    pub height: f32,
    /// The body's height: the page less its top and bottom margins.
    pub body: f32,
    pub columns: usize,
    pub start: SectionStart,
    pub number_start: Option<u32>,
    /// The room above a page's footnotes for their separator.
    pub separator: f32,
}

/// A slice of one block on one page.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub block: usize,
    /// The slice, as distances from the block's top.
    pub from: f32,
    pub to: f32,
    /// Where the slice starts in its column, the repeated header included.
    pub y: f32,
    /// The table's header rows drawn above the slice: their height, or 0.
    pub header: f32,
}

impl Piece {
    /// How much of the column the piece takes.
    pub fn size(&self) -> f32 {
        self.header + self.to - self.from
    }
}

/// Part of a page's body with one section's columns: a continuous section
/// break starts another below it on the same page.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub section: usize,
    /// Its top within the body.
    pub top: f32,
    /// Its height: the tallest column.
    pub height: f32,
    pub columns: Vec<Vec<Piece>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    /// The section the page starts in: its paper, margins, headers and footers.
    pub section: usize,
    /// The number Word prints on it.
    pub number: u32,
    /// The first page of its section.
    pub first: bool,
    /// An empty page an odd or even section start added.
    pub blank: bool,
    pub regions: Vec<Region>,
    /// The footnotes at its foot: each block, and its top below the foot's
    /// top (the separator is above the first).
    pub notes: Vec<(usize, f32)>,
    /// The foot's height, the separator included; 0 without notes.
    pub foot: f32,
}

impl Page {
    fn new(section: usize, number: u32, first: bool, blank: bool) -> Self {
        Page { section, number, first, blank, regions: Vec::new(), notes: Vec::new(), foot: 0.0 }
    }

    pub fn pieces(&self) -> impl Iterator<Item = &Piece> {
        self.regions.iter().flat_map(|r| r.columns.iter().flatten())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub pages: Vec<Page>,
    /// The page each block starts on.
    pub page_of: Vec<usize>,
    /// How many pages each section has, for SECTIONPAGES.
    pub section_pages: Vec<usize>,
}

impl Plan {
    /// Where a point `offset` below a block's top sits: its page, region,
    /// column and distance from the column's top. A point in a block's
    /// dropped space before, or past its last slice, lands on the nearest.
    pub fn locate(&self, block: usize, offset: f32) -> Option<(usize, usize, usize, f32)> {
        let first = *self.page_of.get(block)?;
        let mut best = None;
        for (p, page) in self.pages.iter().enumerate().skip(first) {
            let mut seen = false;
            for (r, region) in page.regions.iter().enumerate() {
                for (c, column) in region.columns.iter().enumerate() {
                    for piece in column.iter().filter(|piece| piece.block == block) {
                        seen = true;
                        // A point on the line between two slices starts the later one.
                        if offset < piece.from - 0.01 {
                            return Some(best.unwrap_or((p, r, c, piece.y + piece.header)));
                        }
                        let y = piece.y + piece.header + (offset - piece.from).max(0.0);
                        best = Some((p, r, c, y.min(piece.y + piece.size())));
                        if offset < piece.to - 0.01 {
                            return best;
                        }
                    }
                }
            }
            if !seen && best.is_some() {
                break;
            }
        }
        best
    }
}

/// A column-filling pass over part of a region.
#[derive(Clone)]
struct Fill {
    height: f32,
    columns: Vec<Vec<Piece>>,
    col: usize,
    y: f32,
    /// The column began at a natural break: a block's space before at its top is dropped.
    natural: bool,
    /// Footnotes: whether they are counted (not while balancing columns),
    /// the separator a page's first note brings, whether the page has notes
    /// already, the room this fill's notes took and their blocks.
    counts_notes: bool,
    separator: f32,
    noted: bool,
    foot: f32,
    notes: Vec<usize>,
}

impl Fill {
    fn new(height: f32, columns: usize, natural: bool) -> Self {
        Self {
            height: height.max(1.0),
            columns: vec![Vec::new(); columns.max(1)],
            col: 0,
            y: 0.0,
            natural,
            counts_notes: false,
            separator: 0.0,
            noted: false,
            foot: 0.0,
            notes: Vec::new(),
        }
    }

    /// The room on the page the footnotes marked in `flow` between `from`
    /// and `to` take. A mark on the line a slice ends at is in that slice;
    /// one in the block's dropped space before is in its first.
    fn note_room(&self, flow: &Flow, from: f32, to: f32) -> f32 {
        if !self.counts_notes || flow.notes.is_empty() {
            return 0.0;
        }
        let first = from <= flow.before + EPS;
        let need: f32 = flow.notes.iter().filter(|n| (first || n.at > from + EPS) && n.at <= to + EPS).map(|n| n.height).sum();
        if need > 0.0 && !self.noted { need + self.separator } else { need }
    }

    /// Takes the footnotes marked between `from` and `to` onto the page.
    fn take_notes(&mut self, flow: &Flow, from: f32, to: f32) {
        let need = self.note_room(flow, from, to);
        if need <= 0.0 {
            return;
        }
        let first = from <= flow.before + EPS;
        for note in flow.notes.iter().filter(|n| (first || n.at > from + EPS) && n.at <= to + EPS) {
            self.notes.extend(note.blocks.clone());
        }
        self.height -= need;
        self.foot += need;
        self.noted = true;
    }

    fn empty(&self) -> bool {
        self.columns[self.col].is_empty()
    }

    fn room(&self) -> f32 {
        self.height - self.y
    }

    /// The next column, after a natural break; false when the region is full.
    fn advance(&mut self) -> bool {
        if self.col + 1 < self.columns.len() {
            self.col += 1;
            self.y = 0.0;
            self.natural = true;
            true
        } else {
            false
        }
    }

    fn push(&mut self, block: usize, from: f32, to: f32, header: f32) {
        let piece = Piece { block, from, to, y: self.y, header };
        self.y += piece.size();
        self.columns[self.col].push(piece);
        self.natural = false;
    }

    /// The tallest column.
    fn used(&self) -> f32 {
        self.columns.iter().map(|c| c.last().map_or(0.0, |p| p.y + p.size())).fold(0.0, f32::max)
    }
}

/// The table's header rows' height, when they repeat.
fn header_height(flow: &Flow) -> f32 {
    if flow.table && flow.header_rows > 0 && flow.header_rows < flow.cuts.len() { flow.cuts[flow.header_rows - 1] } else { 0.0 }
}

/// How much of a block must share a page with the block before it, when
/// that one keeps with next: its first two lines (one with widow control
/// off), a table's header and first row, or all of anything else.
fn head(flow: &Flow) -> f32 {
    let whole = flow.height - flow.after;
    if flow.keep_lines {
        return whole;
    }
    if flow.table {
        return flow.cuts.get(flow.header_rows).copied().unwrap_or(whole);
    }
    if flow.widows_allowed {
        return flow.cuts.first().copied().unwrap_or(whole);
    }
    // Under widow control a paragraph of fewer than four lines never breaks.
    if flow.cuts.len() < 4 { whole } else { flow.cuts[1] }
}

/// The furthest place `flow` may break below `from` within `room`, by Word's
/// rules when `rules` is set, else anywhere a line or row ends. The notes
/// marked above the break take their room from `room` when `notes` is set.
fn cut(flow: &Flow, from: f32, room: f32, rules: bool, notes: Option<&Fill>) -> Option<f32> {
    let n = flow.cuts.len();
    if n < 2 {
        return None;
    }
    let placed = flow.cuts.partition_point(|&c| c <= from + EPS);
    // The last cut is the block's own bottom: breaking there is no break.
    for k in (placed..n - 1).rev() {
        let at = flow.cuts[k];
        if at - from + notes.map_or(0.0, |f| f.note_room(flow, from, at)) > room + EPS {
            continue;
        }
        let here = k + 1 - placed;
        let rest = n - (k + 1);
        if here == 0 {
            break;
        }
        if flow.table {
            if placed == 0 && k < flow.header_rows {
                break;
            }
        } else if rules && !flow.widows_allowed && ((placed == 0 && here < 2) || rest < 2) {
            continue;
        }
        return Some(at);
    }
    None
}

/// Where a table whose next row is taller than `room` breaks inside the
/// row, below `from`: its lowest split that fits, else the room's end.
/// `None` for anything but a table, or with too little room to move on.
fn split(flow: &Flow, from: f32, room: f32) -> Option<f32> {
    // Less than a line's worth of room (under a header taller than the
    // page): the rest runs over the bottom instead.
    if !flow.table || room < SPLIT_ROOM {
        return None;
    }
    let end = flow.height - flow.after;
    let at = flow.splits.iter().rev().find(|&&s| s > from + EPS && s <= from + room + EPS).copied().unwrap_or(from + room);
    (at < end - EPS).then_some(at)
}

/// Places block `i` from `from` into `fill`. `Err` carries where its rest
/// starts when the region ran out of columns.
fn place(fill: &mut Fill, flows: &[Flow], i: usize, mut from: f32, chain_end: usize) -> Result<(), f32> {
    let flow = &flows[i];
    // Keep with next: the chain of blocks that keep with the next, and the
    // head of the block after it, move to a fresh column together when they
    // fit in one.
    if from <= 0.0 && flow.keep_next && !fill.empty() {
        let mut need = 0.0;
        let mut j = i;
        while j < chain_end && flows[j].keep_next && !flows[j].break_after && j + 1 < chain_end && !flows[j + 1].break_before && !flows[j + 1].foot {
            need += flows[j].height;
            j += 1;
        }
        if j > i {
            need += head(&flows[j]);
            if need > fill.room() + EPS && need <= fill.height + EPS && !fill.advance() {
                return Err(from);
            }
        }
    }
    loop {
        if fill.natural && fill.empty() && from <= 0.0 && flow.before > 0.0 {
            from = flow.before.min(flow.height);
        }
        let header = if from > EPS { header_height(flow) } else { 0.0 };
        let header = if header > 0.0 && from >= header - EPS { header } else { 0.0 };
        let room = fill.room() - header;
        let rest = flow.height - from;
        if rest - flow.after + fill.note_room(flow, from, flow.height) <= room + EPS {
            fill.take_notes(flow, from, flow.height);
            fill.push(i, from, flow.height, header);
            return Ok(());
        }
        let first = from <= flow.before + EPS;
        let fits_fresh = rest - flow.after <= fill.height - header + EPS;
        if flow.keep_lines && first && fits_fresh && !fill.empty() {
            if !fill.advance() {
                return Err(from);
            }
            continue;
        }
        // In an empty column a line whose note cannot fit beside it goes
        // anyway, and the note runs up over the body.
        let at = cut(flow, from, room, true, Some(fill)).or_else(|| {
            if fill.empty() { cut(flow, from, room, false, Some(fill)).or_else(|| cut(flow, from, room, false, None)) } else { None }
        });
        // A table row taller than a whole column fits no better in the next,
        // so it starts here, as Word lets rows break across pages.
        let row_end = flow.cuts.iter().copied().find(|&c| c > from + EPS).unwrap_or(flow.height - flow.after);
        let tall = flow.table && row_end - from > fill.height - header + EPS;
        match at {
            Some(at) => {
                fill.take_notes(flow, from, at);
                fill.push(i, from, at, header);
                from = at;
            }
            None if fill.empty() || tall => match split(flow, from, room) {
                // A table row taller than the column breaks inside it, at
                // the lowest line end that fits, else at the column's foot,
                // so the rest of it shows on the next.
                Some(at) => {
                    fill.take_notes(flow, from, at);
                    fill.push(i, from, at, header);
                    from = at;
                }
                // Nothing fits even in an empty column: it runs over the bottom.
                None if fill.empty() => {
                    fill.take_notes(flow, from, flow.height);
                    fill.push(i, from, flow.height, header);
                    return Ok(());
                }
                None => {}
            },
            None => {}
        }
        if !fill.advance() {
            return Err(from);
        }
    }
}

struct Builder<'a> {
    flows: &'a [Flow],
    sections: &'a [Geometry],
    plan: Plan,
    page: Page,
    /// The region being filled, where it starts on the page, and the cursor
    /// it started from (for balancing).
    fill: Fill,
    region_top: f32,
    region_section: usize,
    region_start: (usize, f32, bool),
    /// The room the page's footnotes take at its foot so far.
    page_foot: f32,
}

impl<'a> Builder<'a> {
    fn body(&self, section: usize) -> f32 {
        self.sections[section].body
    }

    fn page_empty(&self) -> bool {
        self.page.regions.iter().all(|r| r.columns.iter().all(Vec::is_empty)) && self.fill.columns.iter().all(Vec::is_empty)
    }

    fn close_region(&mut self) {
        let fill = std::mem::replace(&mut self.fill, Fill::new(1.0, 1, false));
        let height = fill.used();
        self.page.regions.push(Region { section: self.region_section, top: self.region_top, height, columns: fill.columns });
        self.region_top += height;
        if fill.foot > 0.0 {
            // Each note below the ones before it, the separator above the first.
            let mut y = match self.page.notes.last() {
                Some(&(last, top)) => top + self.flows[last].height,
                None => fill.separator,
            };
            for b in fill.notes {
                self.page.notes.push((b, y));
                y += self.flows[b].height;
            }
            self.page_foot += fill.foot;
            self.page.foot = self.page_foot;
        }
    }

    /// Ends the page and starts the next in `section`.
    fn new_page(&mut self, section: usize, natural: bool, cursor: (usize, f32)) {
        self.close_region();
        // A file's start can be any number: the count stops at the largest.
        let number = self.page.number.saturating_add(1);
        let old = std::mem::replace(&mut self.page, Page::new(section, number, false, false));
        self.push_page(old);
        self.page_foot = 0.0;
        self.start_region(section, 0.0, natural, cursor);
    }

    fn push_page(&mut self, page: Page) {
        for block in page.pieces().map(|x| x.block).chain(page.notes.iter().map(|n| n.0)) {
            let at = &mut self.plan.page_of[block];
            if *at == usize::MAX {
                *at = self.plan.pages.len();
            }
        }
        self.plan.pages.push(page);
    }

    fn start_region(&mut self, section: usize, top: f32, natural: bool, cursor: (usize, f32)) {
        let geometry = &self.sections[section];
        self.fill = Fill::new(geometry.body - top - self.page_foot, geometry.columns, natural);
        self.fill.counts_notes = true;
        self.fill.separator = geometry.separator;
        self.fill.noted = self.page_foot > 0.0;
        self.region_top = top;
        self.region_section = section;
        self.region_start = (cursor.0, cursor.1, natural);
    }

    /// Starts section `s` before block `i`.
    fn begin_section(&mut self, s: usize, i: usize) {
        let geometry = &self.sections[s];
        let old = &self.sections[self.region_section];
        let paper_changed = (geometry.width - old.width).abs() > EPS || (geometry.height - old.height).abs() > EPS;
        let start = match geometry.start {
            SectionStart::Continuous | SectionStart::NextColumn if paper_changed => SectionStart::NextPage,
            start => start,
        };
        match start {
            SectionStart::Continuous => {
                self.balance(i);
                self.close_region();
                if self.body(s) - self.region_top - self.page_foot < 1.0 {
                    self.new_page(s, false, (i, 0.0));
                } else {
                    self.start_region(s, self.region_top, false, (i, 0.0));
                }
                return;
            }
            SectionStart::NextColumn if self.fill.columns.len() > 1 => {
                if !self.fill.advance() {
                    self.new_page(s, false, (i, 0.0));
                    self.restart_number(s);
                }
                self.fill.natural = false;
                self.region_section = s;
                return;
            }
            _ => {}
        }
        if self.page_empty() {
            // Nothing on this page yet: it becomes the section's first.
            self.page.section = s;
            self.page.first = true;
            self.page.regions.clear();
            self.start_region(s, 0.0, false, (i, 0.0));
        } else {
            self.new_page(s, false, (i, 0.0));
            self.page.first = true;
        }
        self.restart_number(s);
        let parity = match start {
            SectionStart::EvenPage => Some(0),
            SectionStart::OddPage => Some(1),
            _ => None,
        };
        if let Some(parity) = parity
            && self.page.number % 2 != parity
            && !self.plan.pages.is_empty()
        {
            // A blank page first, so the section starts on the side it asks for.
            let number = self.page.number;
            self.plan.pages.push(Page::new(s, number, false, true));
            self.page.number = number.saturating_add(1);
        }
    }

    fn restart_number(&mut self, s: usize) {
        if let Some(start) = self.sections[s].number_start {
            self.page.number = start;
        }
    }

    /// Balances the region being filled before a continuous section break at
    /// block `end`: the shortest column height that still holds it all.
    fn balance(&mut self, end: usize) {
        if self.fill.columns.len() < 2 || self.fill.columns.iter().all(Vec::is_empty) {
            return;
        }
        let (start, from, natural) = self.region_start;
        let columns = self.fill.columns.len();
        let run = |height: f32| -> Option<Fill> {
            let mut fill = Fill::new(height, columns, natural);
            let mut at = from;
            for i in start..end {
                if place(&mut fill, self.flows, i, at, end).is_err() {
                    return None;
                }
                at = 0.0;
            }
            Some(fill)
        };
        let total: f32 = self.fill.columns.iter().flatten().map(Piece::size).sum();
        // The trial fills count no notes: the region's are already on the page.
        let (mut lo, mut hi) = ((total / columns as f32).max(1.0) - 1.0, self.fill.height);
        let Some(mut best) = run(hi) else { return };
        for _ in 0..24 {
            if hi - lo < 0.5 {
                break;
            }
            let mid = (lo + hi) / 2.0;
            match run(mid) {
                Some(fill) => {
                    hi = mid;
                    best = fill;
                }
                None => lo = mid,
            }
        }
        let fill = std::mem::replace(&mut self.fill, best);
        self.fill.height = fill.height;
        self.fill.counts_notes = fill.counts_notes;
        self.fill.separator = fill.separator;
        self.fill.noted = fill.noted;
        self.fill.foot = fill.foot;
        self.fill.notes = fill.notes;
    }
}

/// Pages for `flows`, the document's blocks in order, in `sections` (at
/// least one), whose ends split the blocks; the last takes every block left.
pub fn paginate(flows: &[Flow], sections: &[Geometry]) -> Plan {
    let first = sections.first().map_or(1, |s| s.number_start.unwrap_or(1));
    let mut b = Builder {
        flows,
        sections,
        plan: Plan { pages: Vec::new(), page_of: vec![usize::MAX; flows.len()], section_pages: vec![0; sections.len()] },
        page: Page::new(0, first, true, false),
        fill: Fill::new(1.0, 1, false),
        region_top: 0.0,
        region_section: 0,
        region_start: (0, 0.0, false),
        page_foot: 0.0,
    };
    if !sections.is_empty() {
        b.start_region(0, 0.0, false, (0, 0.0));
    }
    let mut s = 0;
    let mut hard = false;
    for i in 0..flows.len() {
        if flows[i].foot {
            continue;
        }
        while s + 1 < sections.len() && i >= sections[s].end {
            s += 1;
            b.begin_section(s, i);
        }
        let end = sections.get(s).map_or(flows.len(), |g| g.end.min(flows.len()));
        let end = if s + 1 >= sections.len() { flows.len() } else { end };
        if (hard || flows[i].break_before) && !b.page_empty() {
            b.new_page(s, false, (i, 0.0));
        }
        let mut from = 0.0;
        while let Err(rest) = place(&mut b.fill, flows, i, from, end) {
            b.new_page(s, true, (i, rest));
            from = rest;
        }
        hard = flows[i].break_after;
    }
    b.close_region();
    let last = std::mem::replace(&mut b.page, Page::new(0, 0, false, false));
    b.push_page(last);
    let mut plan = b.plan;
    for page in &plan.pages {
        if let Some(count) = plan.section_pages.get_mut(page.section) {
            *count += 1;
        }
    }
    // A block no page holds (none can be: every block gets a piece) starts where the one before did.
    for i in 0..plan.page_of.len() {
        if plan.page_of[i] == usize::MAX {
            plan.page_of[i] = if i == 0 { 0 } else { plan.page_of[i - 1] };
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{BreakHint, paginate as old_paginate};

    const LINE: f32 = 20.0;

    /// A paragraph of `lines` lines with `before` and `after` around them.
    fn para(lines: usize, before: f32, after: f32) -> Flow {
        let cuts = (1..=lines).map(|k| before + k as f32 * LINE).collect();
        Flow { height: before + lines as f32 * LINE + after, before, after, cuts, ..Default::default() }
    }

    fn table(rows: usize, header_rows: usize) -> Flow {
        Flow { height: rows as f32 * LINE, cuts: (1..=rows).map(|k| k as f32 * LINE).collect(), table: true, header_rows, ..Default::default() }
    }

    fn section(end: usize, body: f32) -> Geometry {
        Geometry { end, width: 600.0, height: body + 100.0, body, columns: 1, start: SectionStart::NextPage, number_start: None, separator: 10.0 }
    }

    /// Each page's pieces as (block, from, to).
    fn slices(plan: &Plan) -> Vec<Vec<(usize, f32, f32)>> {
        plan.pages.iter().map(|p| p.pieces().map(|x| (x.block, x.from, x.to)).collect()).collect()
    }

    /// Each page's first block.
    fn starts(plan: &Plan) -> Vec<usize> {
        plan.pages.iter().filter_map(|p| p.pieces().next().map(|x| x.block)).collect()
    }

    #[test]
    fn blocks_fill_a_page_then_the_next() {
        let flows = vec![para(3, 0.0, 0.0); 5];
        let plan = paginate(&flows, &[section(5, 130.0)]);
        // 60 px a block, 130 a page: two blocks fit whole, the third splits only if widows allow (3 lines can't split).
        assert_eq!(starts(&plan), [0, 2, 4]);
        assert_eq!(plan.page_of, [0, 0, 1, 1, 2]);
        assert_eq!(plan.pages.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn widow_and_orphan_control_keep_two_lines_either_side() {
        // Room for 4 of 5 lines: Word leaves 3 and moves 2, never one alone.
        let plan = paginate(&[para(5, 0.0, 0.0)], &[section(1, 80.0)]);
        assert_eq!(slices(&plan), [vec![(0, 0.0, 60.0)], vec![(0, 60.0, 100.0)]]);
        // With widow control off it fills the page.
        let loose = Flow { widows_allowed: true, ..para(5, 0.0, 0.0) };
        let plan = paginate(&[loose], &[section(1, 80.0)]);
        assert_eq!(slices(&plan), [vec![(0, 0.0, 80.0)], vec![(0, 80.0, 100.0)]]);
        // One line of room at the bottom: the whole paragraph moves, leaving no orphan.
        let plan = paginate(&[para(5, 0.0, 0.0), para(4, 0.0, 0.0)], &[section(2, 120.0)]);
        assert_eq!(slices(&plan), [vec![(0, 0.0, 100.0)], vec![(1, 0.0, 80.0)]]);
    }

    #[test]
    fn keep_with_next_moves_a_heading_to_its_text() {
        let heading = Flow { keep_next: true, ..para(1, 0.0, 0.0) };
        let flows = vec![para(4, 0.0, 0.0), heading, para(4, 0.0, 0.0)];
        // The heading fits at the bottom of the page, its text's first two lines do not.
        let plan = paginate(&flows, &[section(3, 110.0)]);
        assert_eq!(starts(&plan), [0, 1]);
        // A chain of two headings moves together.
        let flows = vec![para(3, 0.0, 0.0), Flow { keep_next: true, ..para(1, 0.0, 0.0) }, Flow { keep_next: true, ..para(1, 0.0, 0.0) }, para(4, 0.0, 0.0)];
        let plan = paginate(&flows, &[section(4, 130.0)]);
        assert_eq!(starts(&plan), [0, 1]);
        // A chain taller than a page keeps nothing.
        let flows = vec![para(1, 0.0, 0.0), Flow { keep_next: true, ..para(6, 0.0, 0.0) }, para(6, 0.0, 0.0)];
        let plan = paginate(&flows, &[section(3, 100.0)]);
        assert_eq!(slices(&plan)[0], [(0, 0.0, 20.0), (1, 0.0, 80.0)]);
    }

    #[test]
    fn keep_lines_together_moves_the_paragraph_whole() {
        let flows = vec![para(3, 0.0, 0.0), Flow { keep_lines: true, ..para(5, 0.0, 0.0) }];
        let plan = paginate(&flows, &[section(2, 150.0)]);
        assert_eq!(slices(&plan), [vec![(0, 0.0, 60.0)], vec![(1, 0.0, 100.0)]]);
        // Taller than a page, it breaks where it is.
        let flows = vec![para(1, 0.0, 0.0), Flow { keep_lines: true, ..para(8, 0.0, 0.0) }];
        let plan = paginate(&flows, &[section(2, 100.0)]);
        assert_eq!(slices(&plan), [vec![(0, 0.0, 20.0), (1, 0.0, 80.0)], vec![(1, 80.0, 160.0)]]);
    }

    #[test]
    fn page_breaks_before_and_after() {
        let flows = vec![para(1, 0.0, 0.0), Flow { break_before: true, ..para(1, 0.0, 0.0) }, Flow { break_after: true, ..para(1, 0.0, 0.0) }, para(1, 0.0, 0.0)];
        let plan = paginate(&flows, &[section(4, 500.0)]);
        assert_eq!(starts(&plan), [0, 1, 3]);
        // A break before on a page's first block adds no empty page.
        let flows = vec![Flow { break_before: true, ..para(1, 0.0, 0.0) }];
        assert_eq!(paginate(&flows, &[section(1, 500.0)]).pages.len(), 1);
    }

    #[test]
    fn space_before_drops_after_a_natural_break_but_not_a_hard_one() {
        let flows = vec![para(4, 0.0, 0.0), para(2, 12.0, 6.0)];
        let plan = paginate(&flows, &[section(2, 100.0)]);
        assert_eq!(slices(&plan)[1], [(1, 12.0, 58.0)]);
        let flows = vec![para(4, 0.0, 0.0), Flow { break_before: true, ..para(2, 12.0, 6.0) }];
        let plan = paginate(&flows, &[section(2, 1000.0)]);
        assert_eq!(slices(&plan)[1], [(1, 0.0, 58.0)]);
        // Space after hangs past the bottom.
        let flows = vec![para(4, 0.0, 30.0)];
        assert_eq!(paginate(&flows, &[section(1, 80.0)]).pages.len(), 1);
    }

    #[test]
    fn a_table_breaks_between_rows_and_repeats_its_header() {
        let plan = paginate(&[table(12, 1)], &[section(1, 100.0)]);
        let pieces: Vec<Vec<(f32, f32, f32)>> = plan.pages.iter().map(|p| p.pieces().map(|x| (x.from, x.to, x.header)).collect()).collect();
        // 5 rows a page; each later page repeats the 20 px header, so it holds 4 body rows.
        assert_eq!(pieces, [vec![(0.0, 100.0, 0.0)], vec![(100.0, 180.0, 20.0)], vec![(180.0, 240.0, 20.0)]]);
        // No header left alone at a page's bottom.
        let plan = paginate(&[para(4, 0.0, 0.0), table(3, 1)], &[section(2, 100.0)]);
        assert_eq!(starts(&plan), [0, 1]);
    }

    #[test]
    fn a_block_taller_than_an_empty_page_breaks_where_it_can() {
        // Too few lines for widow control: it breaks anyway rather than never fit.
        let tall = Flow { height: 300.0, ..Default::default() };
        let plan = paginate(&[para(1, 0.0, 0.0), tall, para(1, 0.0, 0.0)], &[section(3, 100.0)]);
        assert_eq!(slices(&plan), [vec![(0, 0.0, 20.0)], vec![(1, 0.0, 300.0)], vec![(2, 0.0, 20.0)]]);
    }

    #[test]
    fn a_table_row_taller_than_a_page_breaks_inside_it_onto_as_many_pages_as_it_needs() {
        // One 250 px row of 25 lines in a 100 px body: it breaks at line ends, 100 px a page.
        let lines: Vec<f32> = (1..=25).map(|k| k as f32 * 10.0).collect();
        let row = Flow { height: 250.0, cuts: vec![250.0], splits: lines, table: true, ..Default::default() };
        let plan = paginate(&[para(1, 0.0, 0.0), row.clone()], &[section(2, 100.0)]);
        assert_eq!(slices(&plan), [vec![(0, 0.0, 20.0), (1, 0.0, 80.0)], vec![(1, 80.0, 180.0)], vec![(1, 180.0, 250.0)]]);
        // Where the cells' lines never line up, at each page's foot.
        let plan = paginate(&[Flow { splits: Vec::new(), ..row.clone() }], &[section(1, 100.0)]);
        assert_eq!(slices(&plan), [vec![(0, 0.0, 100.0)], vec![(0, 100.0, 200.0)], vec![(0, 200.0, 250.0)]]);
        // Under a repeated header row, the rest of the tall row's lines fill each page below it.
        let lines: Vec<f32> = (1..=25).map(|k| 20.0 + k as f32 * 10.0).collect();
        let headed = Flow { height: 270.0, cuts: vec![20.0, 270.0], splits: lines, table: true, header_rows: 1, ..Default::default() };
        let plan = paginate(&[headed], &[section(1, 100.0)]);
        let pieces: Vec<Vec<(f32, f32, f32)>> = plan.pages.iter().map(|p| p.pieces().map(|x| (x.from, x.to, x.header)).collect()).collect();
        assert_eq!(pieces, [vec![(0.0, 100.0, 0.0)], vec![(100.0, 180.0, 20.0)], vec![(180.0, 260.0, 20.0)], vec![(260.0, 270.0, 20.0)]]);
        // A paragraph's one line taller than the page still runs over: only rows split.
        let plan = paginate(&[Flow { height: 300.0, cuts: vec![300.0], ..Default::default() }], &[section(1, 100.0)]);
        assert_eq!(slices(&plan), [vec![(0, 0.0, 300.0)]]);
    }

    #[test]
    fn page_numbers_stop_at_the_largest_instead_of_overflowing() {
        let start = Geometry { number_start: Some(u32::MAX - 1), ..section(4, 100.0) };
        let plan = paginate(&vec![para(4, 0.0, 0.0); 4], &[start]);
        assert_eq!(plan.pages.iter().map(|p| p.number).collect::<Vec<_>>(), [u32::MAX - 1, u32::MAX, u32::MAX, u32::MAX]);
        // An even section start after the largest odd number adds its blank page without overflowing.
        let even = Geometry { start: SectionStart::EvenPage, number_start: None, ..section(2, 100.0) };
        let plan = paginate(&vec![para(1, 0.0, 0.0); 2], &[Geometry { number_start: Some(u32::MAX), ..section(1, 100.0) }, even]);
        assert!(plan.pages.iter().all(|p| p.number == u32::MAX), "{:?}", plan.pages.iter().map(|p| p.number).collect::<Vec<_>>());
    }

    #[test]
    fn columns_fill_in_turn_and_balance_at_a_continuous_break() {
        let two = Geometry { columns: 2, ..section(4, 100.0) };
        let plan = paginate(&vec![para(4, 0.0, 0.0); 4], std::slice::from_ref(&two));
        let columns: Vec<Vec<usize>> = plan.pages[0].regions[0].columns.iter().map(|c| c.iter().map(|p| p.block).collect()).collect();
        assert_eq!(columns, [vec![0], vec![1]]);
        assert_eq!(plan.pages.len(), 2);
        // A continuous break after three blocks of two columns: balanced, two in the first column, one in the second.
        let next = Geometry { start: SectionStart::Continuous, ..section(4, 400.0) };
        let plan = paginate(&vec![para(2, 0.0, 0.0); 4], &[Geometry { end: 3, ..Geometry { columns: 2, ..section(3, 400.0) } }, next]);
        assert_eq!(plan.pages.len(), 1);
        let page = &plan.pages[0];
        let balanced: Vec<Vec<usize>> = page.regions[0].columns.iter().map(|c| c.iter().map(|p| p.block).collect()).collect();
        assert_eq!(balanced, [vec![0, 1], vec![2]]);
        assert_eq!((page.regions[1].section, page.regions[1].top), (1, 80.0));
    }

    #[test]
    fn sections_start_pages_restart_numbers_and_add_blank_pages() {
        let odd = Geometry { start: SectionStart::OddPage, number_start: None, ..section(3, 100.0) };
        let plan = paginate(&vec![para(1, 0.0, 0.0); 3], &[section(1, 100.0), odd]);
        // Page 1, then a blank page 2, so the section starts on page 3.
        assert_eq!(plan.pages.iter().map(|p| (p.number, p.blank, p.section)).collect::<Vec<_>>(), [(1, false, 0), (2, true, 1), (3, false, 1)]);
        assert!(plan.pages[2].first);
        let roman = Geometry { number_start: Some(1), ..section(3, 100.0) };
        let plan = paginate(&vec![para(1, 0.0, 0.0); 3], &[section(1, 100.0), roman]);
        assert_eq!(plan.pages.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 1]);
        assert_eq!(plan.section_pages, [1, 1]);
        // A continuous section on other paper starts a page.
        let landscape = Geometry { start: SectionStart::Continuous, width: 800.0, ..section(2, 100.0) };
        assert_eq!(paginate(&vec![para(1, 0.0, 0.0); 2], &[section(1, 100.0), landscape]).pages.len(), 2);
    }

    #[test]
    fn locate_finds_a_point_on_its_page_and_column() {
        let plan = paginate(&[para(5, 0.0, 0.0)], &[section(1, 80.0)]);
        assert_eq!(plan.locate(0, 10.0), Some((0, 0, 0, 10.0)));
        assert_eq!(plan.locate(0, 70.0), Some((1, 0, 0, 10.0)));
        assert_eq!(plan.locate(0, 500.0), Some((1, 0, 0, 40.0)));
    }

    #[test]
    fn page_breaks_agree_with_the_dashed_rule_hints_for_unbreakable_blocks() {
        // Blocks that never split break where the old one-sheet pagination put them.
        let heights = [40.0, 70.0, 30.0, 55.0, 20.0, 90.0, 10.0, 35.0];
        let hints: Vec<BreakHint> = (0..heights.len()).map(|i| BreakHint { before: i == 3, after: i == 5 }).collect();
        let flows: Vec<Flow> = heights.iter().zip(&hints).map(|(&h, hint)| Flow { height: h, break_before: hint.before, break_after: hint.after, ..Default::default() }).collect();
        let plan = paginate(&flows, &[section(heights.len(), 120.0)]);
        let ours: Vec<Vec<usize>> = plan.pages.iter().map(|p| p.pieces().map(|x| x.block).collect()).collect();
        assert_eq!(ours, old_paginate(&heights, &hints, 120.0));
    }

    /// A paragraph of `lines` lines with a footnote `note` px tall marked on
    /// line `line` (from 1), the note's block being `block`.
    fn noted(lines: usize, line: usize, block: usize, note: f32) -> Flow {
        Flow { notes: vec![Foot { at: line as f32 * LINE, blocks: block..block + 1, height: note }], ..para(lines, 0.0, 0.0) }
    }

    fn note(height: f32) -> Flow {
        Flow { height, foot: true, ..Default::default() }
    }

    #[test]
    fn a_footnote_sits_at_the_foot_of_its_marks_page_and_shortens_the_body() {
        // 60 px of text with a 20 px note under a 10 px separator leaves 10 px: the next paragraph moves.
        let flows = vec![noted(3, 2, 2, 20.0), para(2, 0.0, 0.0), note(20.0)];
        let plan = paginate(&flows, &[section(3, 100.0)]);
        assert_eq!(slices(&plan), [vec![(0, 0.0, 60.0)], vec![(1, 0.0, 40.0)]]);
        assert_eq!((plan.pages[0].notes.clone(), plan.pages[0].foot), (vec![(2, 10.0)], 30.0));
        assert_eq!(plan.page_of, [0, 1, 0]);
        // Without the note both fit on one page.
        let plan = paginate(&[para(3, 0.0, 0.0), para(2, 0.0, 0.0)], &[section(2, 100.0)]);
        assert_eq!(plan.pages.len(), 1);
    }

    #[test]
    fn a_line_whose_note_does_not_fit_moves_to_the_next_page_with_it() {
        // Five lines fill the page; the note on the last does not fit below them.
        let flows = vec![noted(5, 5, 1, 20.0), note(20.0)];
        let plan = paginate(&flows, &[section(2, 100.0)]);
        // Widow control leaves three lines and moves two, the marked one with its note.
        assert_eq!(slices(&plan), [vec![(0, 0.0, 60.0)], vec![(0, 60.0, 100.0)]]);
        assert!(plan.pages[0].notes.is_empty());
        assert_eq!(plan.pages[1].notes, [(1, 10.0)]);
        assert_eq!(plan.page_of, [0, 1]);
        // A note on the first line stays with it on the first page.
        let flows = vec![noted(5, 1, 1, 20.0), note(20.0)];
        let plan = paginate(&flows, &[section(2, 100.0)]);
        assert_eq!(slices(&plan), [vec![(0, 0.0, 60.0)], vec![(0, 60.0, 100.0)]]);
        assert_eq!(plan.page_of, [0, 0]);
    }

    #[test]
    fn a_pages_notes_stack_under_one_separator_in_their_marks_order() {
        let flows = vec![noted(1, 1, 3, 12.0), noted(1, 1, 4, 8.0), para(1, 0.0, 0.0), note(12.0), note(8.0)];
        let plan = paginate(&flows, &[section(5, 200.0)]);
        assert_eq!(plan.pages.len(), 1);
        assert_eq!(plan.pages[0].notes, [(3, 10.0), (4, 22.0)]);
        assert_eq!(plan.pages[0].foot, 30.0);
        // A note taller than the page still goes with its line, on a page of its own.
        let flows = vec![para(2, 0.0, 0.0), noted(1, 1, 2, 500.0), note(500.0)];
        let plan = paginate(&flows, &[section(3, 100.0)]);
        assert_eq!(starts(&plan), [0, 1]);
        assert_eq!(plan.page_of[2], 1);
    }

    #[test]
    fn five_hundred_pages_paginate_in_well_under_a_frame() {
        let flows: Vec<Flow> = (0..4000).map(|i| if i % 8 == 0 { Flow { keep_next: true, ..para(1, 12.0, 6.0) } } else { para(5 + i % 4, 0.0, 10.0) }).collect();
        let start = std::time::Instant::now();
        let plan = paginate(&flows, &[section(flows.len(), 900.0)]);
        let took = start.elapsed();
        assert!(plan.pages.len() > 400, "{} pages", plan.pages.len());
        assert!(took.as_millis() < 50, "{took:?}");
    }
}
