//! Text boxes, shapes, groups and floating pictures at their anchors
//! (ENG-9523), from `RichDocument::floats` (markie-office `docx/drawing.rs`).
//!
//! The objects draw on two layers of the sheet: those behind the text under
//! the blocks, the rest over them, each in the file's z order. They take no
//! part in the blocks' layout, so they move no text, with two exceptions
//! that keep the text readable until text wrap and pages exist:
//!
//! - An object anchored to a paragraph that the text wraps around (square,
//!   tight, through, top and bottom), or a shape inline in the text, keeps
//!   room above its paragraph's text: the text runs below it, as top and
//!   bottom wrap has it. Wrapping lines beside it needs per-line exclusions
//!   in `flow.rs`.
//! - Continuous view has no pages, so the explicit page breaks stand for
//!   them. A page whose objects are placed against the page (a cover page)
//!   keeps the text after its break below its lowest object. Page view draws
//!   real pages (view_page.rs) and places each object on the page that holds
//!   its anchor, so it keeps only the room above paragraphs.
//!
//! That room is not in the blocks' measured heights (sheet.rs): the plan
//! counts it on top of them, and the sheet draws it as a spacer before the
//! block, so a block's cached height never includes it.

use std::collections::HashMap;
use std::ops::Range;

use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use markie_office::model::{Block, DrawnShape, FloatTop, FloatWrap, FloatingObject, PathStep, ShapeColor, ShapeFill, ShapeLine, ShapePath, TextAnchor};

use super::{DocKey, LookKey, PageColors, ViewMode, WordView, rgb_hsla};
use crate::layout::{self, Alignment, BreakHint, PX_PER_POINT};
use crate::sheet::{self, Slot};

/// Where the floating objects sit on the sheet, kept from frame to frame.
#[derive(Default)]
pub(super) struct Floats {
    /// What the per-document part was read under: the document, the look and the block count.
    key: Option<(DocKey, LookKey, usize)>,
    /// The block each object is drawn with: its anchor paragraph's, through
    /// the text boxes and table cells it sits in.
    pub(super) anchors: Vec<Option<usize>>,
    /// The room each block keeps above its text for objects anchored to it.
    pub(super) reserve: Vec<f32>,
    /// The inline shapes' widths in each block, side by side.
    inline_width: Vec<f32>,
    /// The first block of each page, from the explicit page breaks.
    firsts: Vec<usize>,
    /// The block whose top takes the room that ends page k, by k.
    pad_blocks: Vec<usize>,
    /// The lowest edge of each page's objects placed against the page, in
    /// points from the page's top.
    page_bottoms: Vec<Option<f32>>,
    /// This frame: the room above each block, every object's box in the
    /// sheet's content, the lowest box edge and the sheet's height.
    pub(super) extra: Vec<f32>,
    pub(super) placed: Vec<Placed>,
    bottom: f32,
    total: f32,
    /// The part of the sheet's content on screen, and the room drawn beyond it.
    pub(super) view: Option<(Range<f32>, f32)>,
}

/// One object's box in the sheet's content, in pixels. In Page view, x is
/// from the body's left edge and y down the pages (view_page.rs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placed {
    pub(super) index: usize,
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
}

fn hsla_of(color: &ShapeColor) -> Hsla {
    let mut out = rgb_hsla(crate::colors::parse_hex(&color.rgb).unwrap_or([0, 0, 0]));
    out.a = color.alpha.clamp(0.0, 1.0) as f32;
    out
}

/// A fill as GPUI paints it. DrawingML's gradient angle runs clockwise from
/// "to the right"; CSS's from "to the top". GPUI takes two stops: the first
/// and the last.
fn background(fill: &ShapeFill) -> Background {
    match fill {
        ShapeFill::Solid(color) => hsla_of(color).into(),
        ShapeFill::Gradient { angle_degrees, stops } => {
            let (Some(first), Some(last)) = (stops.first(), stops.last()) else { return transparent_black().into() };
            let angle = ((*angle_degrees + 90.0).rem_euclid(360.0)) as f32;
            linear_gradient(angle, linear_color_stop(hsla_of(&first.1), first.0 as f32), linear_color_stop(hsla_of(&last.1), last.0 as f32))
        }
    }
}

/// The color text on a fill is judged against: a gradient's first stop.
fn fill_rgb(fill: &ShapeFill) -> Option<[u8; 3]> {
    let color = match fill {
        ShapeFill::Solid(color) => color,
        ShapeFill::Gradient { stops, .. } => &stops.first()?.1,
    };
    (color.alpha >= 0.5).then(|| crate::colors::parse_hex(&color.rgb)).flatten()
}

fn line_px(line: &ShapeLine, scale: f32) -> Pixels {
    // GPUI drops edges thinner than a pixel; Word never draws a hairline thinner.
    px((line.width_points as f32 * scale).max(1.0))
}

/// A shape's outlines, filled and stroked, in points from `origin`.
fn paint_paths(origin: Point<Pixels>, scale: f32, paths: &[ShapePath], fill: Option<Background>, line: Option<&ShapeLine>, window: &mut Window) {
    let at = |x: f64, y: f64| point(origin.x + px(x as f32 * scale), origin.y + px(y as f32 * scale));
    let trace = |mut builder: PathBuilder, path: &ShapePath| {
        for step in &path.steps {
            match *step {
                PathStep::Move(x, y) => builder.move_to(at(x, y)),
                PathStep::Line(x, y) => builder.line_to(at(x, y)),
                PathStep::Cubic(p) => builder.cubic_bezier_to(at(p[4], p[5]), at(p[0], p[1]), at(p[2], p[3])),
                PathStep::Close => builder.close(),
            }
        }
        builder.build().ok()
    };
    for path in paths {
        if path.filled
            && let Some(fill) = fill
            && let Some(built) = trace(PathBuilder::fill(), path)
        {
            window.paint_path(built, fill);
        }
        if path.stroked && let Some(line) = line {
            let width = line_px(line, scale);
            let mut builder = PathBuilder::stroke(width);
            if line.dashed {
                builder = builder.dash_array(&[width * 4.0, width * 3.0]);
            }
            if let Some(built) = trace(builder, path) {
                window.paint_path(built, hsla_of(&line.color));
            }
        }
    }
}

impl WordView {
    /// Read where each object is drawn and what room it keeps, once per
    /// document and look.
    fn prepare_floats(&mut self, key: (DocKey, LookKey, usize)) {
        let doc = self.editor.rich();
        let scale = PX_PER_POINT * self.zoom;
        let n = doc.blocks.len();
        // Text box paragraphs (and those of tables in boxes) to their box.
        let mut in_box: HashMap<&str, usize> = HashMap::new();
        for (i, float) in doc.floats.iter().enumerate() {
            for block in float.shapes.iter().filter_map(|s| s.text.as_ref()).flat_map(|t| &t.blocks) {
                match block {
                    Block::Paragraph(id) => {
                        in_box.insert(id, i);
                    }
                    Block::Table(id) => {
                        for table in doc.tables.iter().filter(|t| &t.id == id) {
                            for pid in table.rows.iter().flat_map(|r| &r.cells).flat_map(|c| &c.paragraph_ids) {
                                in_box.insert(pid, i);
                            }
                        }
                    }
                }
            }
        }
        let block_of = &self.sheet.block_of;
        let anchor_of = |index: usize| {
            let mut id = doc.floats[index].paragraph_id.as_str();
            // Boxes in boxes are few levels deep; a cycle is not followed.
            for _ in 0..8 {
                if let Some(&block) = block_of.get(id) {
                    return Some(block);
                }
                id = doc.floats[*in_box.get(id)?].paragraph_id.as_str();
            }
            None
        };
        let anchors: Vec<Option<usize>> = (0..doc.floats.len()).map(anchor_of).collect();
        let mut reserve = vec![0f32; n];
        let mut inline_width = vec![0f32; n];
        for (float, anchor) in doc.floats.iter().zip(&anchors) {
            // Room only in the paragraph that holds it, not in a cell or a box.
            let Some(b) = *anchor else { continue };
            if !matches!(&doc.blocks[b], Block::Paragraph(id) if *id == float.paragraph_id) {
                continue;
            }
            if float.inline {
                reserve[b] = reserve[b].max(float.height_points as f32 * scale);
                inline_width[b] += float.width_points as f32 * scale;
            } else if let FloatTop::Paragraph(dy) = float.top
                && float.wrap != FloatWrap::None
                && !float.behind_text
            {
                reserve[b] = reserve[b].max(((dy + float.height_points + float.distance_points[2]) as f32 * scale).max(0.0));
            }
        }
        // Pages from the explicit breaks. A break-only paragraph takes the
        // room that ends its page above its marker; otherwise the next page's
        // first block takes it.
        let mut firsts = vec![0usize];
        let mut pad_blocks = Vec::new();
        let hints = &self.sheet.hints;
        for i in 0..n {
            let hint = hints.get(i).copied().unwrap_or_default();
            if hint.before && i > 0 && firsts.last() != Some(&i) {
                firsts.push(i);
                pad_blocks.push(i);
            }
            if hint.after && i + 1 < n && firsts.last() != Some(&(i + 1)) {
                let only_break = matches!(&doc.blocks[i], Block::Paragraph(id) if self.editor.paragraph(id).is_some_and(|p| p.text.trim().is_empty()));
                firsts.push(i + 1);
                pad_blocks.push(if only_break { i } else { i + 1 });
            }
        }
        let mut page_bottoms: Vec<Option<f32>> = vec![None; firsts.len()];
        for (float, anchor) in doc.floats.iter().zip(&anchors) {
            if let (Some(b), FloatTop::Page(y)) = (*anchor, float.top) {
                let page = firsts.partition_point(|&f| f <= b) - 1;
                let bottom = (y + float.height_points + float.distance_points[2]) as f32;
                page_bottoms[page] = Some(page_bottoms[page].map_or(bottom, |b: f32| b.max(bottom)));
            }
        }
        self.sheet.floats = Floats { key: Some(key), anchors, reserve, inline_width, firsts, pad_blocks, page_bottoms, ..Floats::default() };
    }

    /// Page view: each object's anchor and the room above each block, read
    /// once per document and look. Returns whether the file has objects.
    pub(super) fn page_floats(&mut self) -> bool {
        if self.editor.rich().floats.is_empty() {
            if self.sheet.floats.key.is_some() {
                self.sheet.floats = Floats::default();
            }
            return false;
        }
        let (Some(doc), Some(look)) = (self.sheet.doc, self.sheet.look) else { return false };
        let key = (doc, look, self.editor.rich().blocks.len());
        if self.sheet.floats.key != Some(key) {
            self.prepare_floats(key);
        }
        true
    }

    /// The room block `i` keeps above its text for objects anchored to it.
    pub(super) fn float_reserve(&self, i: usize) -> f32 {
        self.sheet.floats.reserve.get(i).copied().unwrap_or(0.0)
    }

    /// Where block `b`'s first inline shape starts in a column `width` wide:
    /// where its paragraph's alignment puts the shapes, side by side.
    pub(super) fn inline_start(&self, b: usize, width: f32) -> f32 {
        let row = self.sheet.floats.inline_width.get(b).copied().unwrap_or(0.0);
        let look = match &self.editor.rich().blocks[b] {
            Block::Paragraph(id) => self.editor.paragraph(id).map(layout::paragraph_look),
            Block::Table(_) => None,
        };
        let start = match look.as_ref().map(|a| a.alignment) {
            Some(Alignment::Center) => (width - row) / 2.0,
            Some(Alignment::Right) => width - row,
            _ => look.map_or(0.0, |a| a.indent_px * self.zoom),
        };
        start.max(0.0)
    }

    /// This frame's boxes and room, from the blocks' heights. Returns the
    /// slots with that room counted in, when there is any: the plan places
    /// the blocks by them.
    pub(super) fn place_floats(&mut self) -> Option<Vec<Slot>> {
        let n = self.editor.rich().blocks.len();
        if self.editor.rich().floats.is_empty() {
            if self.sheet.floats.key.is_some() {
                self.sheet.floats = Floats::default();
            }
            return None;
        }
        let key = (self.sheet.doc?, self.sheet.look?, n);
        if self.sheet.floats.key != Some(key) {
            self.prepare_floats(key);
        }
        let doc = self.editor.rich();
        let scale = PX_PER_POINT * self.zoom;
        let l = doc.page_layout;
        let margin_top = l.margin_top_points as f32 * scale;
        let width = self.sheet.width.unwrap_or(((l.width_points - l.margin_left_points - l.margin_right_points) as f32 * scale).max(0.0));
        let base = sheet::tops(&self.sheet.slots);
        let floats = &mut self.sheet.floats;
        let pages = floats.firsts.len();
        let mut origin = vec![0f32; pages];
        let mut tops = vec![0f32; n + 1];
        let mut pads = vec![0f32; n];
        let mut extra = vec![0f32; n];
        let mut sum = 0f32;
        let mut page = 0usize;
        for i in 0..n {
            let top = base.get(i).copied().unwrap_or(0.0) + sum;
            tops[i] = top;
            // The room ending the page before, then the page that starts here.
            let mut pad = 0f32;
            let ending = |k: usize, origin: &[f32]| floats.page_bottoms[k].map_or(0.0, |b| (origin[k] + b * scale - top).max(0.0));
            if page + 1 < pages && floats.firsts[page + 1] == i {
                if floats.pad_blocks[page] == i {
                    pad = ending(page, &origin);
                }
                page += 1;
            }
            if floats.firsts[page] == i {
                origin[page] = top + pad - margin_top;
            }
            // A break-only paragraph ends its own page.
            if page + 1 < pages && floats.pad_blocks[page] == i && floats.firsts[page + 1] != i {
                pad = pad.max(ending(page, &origin));
            }
            pads[i] = pad;
            extra[i] = pad + floats.reserve.get(i).copied().unwrap_or(0.0);
            sum += extra[i];
        }
        tops[n] = base.get(n).copied().unwrap_or(0.0) + sum;
        // Each object's box.
        let mut placed = Vec::with_capacity(doc.floats.len());
        let mut inline_at: HashMap<usize, f32> = HashMap::new();
        let mut bottom = 0f32;
        for (index, float) in doc.floats.iter().enumerate() {
            let Some(b) = self.sheet.floats.anchors.get(index).copied().flatten() else { continue };
            let page = self.sheet.floats.firsts.partition_point(|&f| f <= b).saturating_sub(1);
            let (w, h) = (float.width_points as f32 * scale, float.height_points as f32 * scale);
            let x = if float.inline {
                let at = inline_at.entry(b).or_insert_with(|| self.inline_start(b, width));
                let x = *at;
                *at += w;
                x
            } else {
                (float.left_points - l.margin_left_points) as f32 * scale
            };
            let y = match float.top {
                _ if float.inline => tops[b] + pads[b],
                FloatTop::Page(y) => origin[page] + y as f32 * scale,
                FloatTop::Paragraph(dy) => tops[b] + pads[b] + dy as f32 * scale,
            };
            bottom = bottom.max(y + h);
            placed.push(Placed { index, x, y, w, h });
        }
        let any = extra.iter().any(|e| *e > 0.0);
        let floats = &mut self.sheet.floats;
        floats.extra = extra;
        floats.placed = placed;
        floats.bottom = bottom;
        floats.total = tops[n];
        if !any {
            return None;
        }
        let mut slots = self.sheet.slots.clone();
        for (slot, extra) in slots.iter_mut().zip(&self.sheet.floats.extra) {
            match &mut slot.height {
                Some(h) => *h += extra,
                None => slot.guess += extra,
            }
        }
        Some(slots)
    }

    /// The objects this frame draws: those whose box reaches into the view
    /// or the room beyond it, wherever their anchor block is, in paint order:
    /// behind the text first, then by the file's z order.
    fn shown_floats(&self) -> Vec<&Placed> {
        let floats = &self.sheet.floats;
        let doc = self.editor.rich();
        let mut shown: Vec<&Placed> = floats
            .placed
            .iter()
            .filter(|p| floats.view.as_ref().is_none_or(|(view, spare)| p.y < view.end + spare && p.y + p.h > view.start - spare))
            .collect();
        shown.sort_by_key(|p| {
            let float = &doc.floats[p.index];
            (!float.behind_text, float.z_order, p.index)
        });
        shown
    }

    /// The room block `i` keeps above itself this frame, if any.
    pub(super) fn float_room(&self, i: usize) -> Option<f32> {
        self.sheet.floats.extra.get(i).copied().filter(|e| *e > 0.0)
    }

    /// The layer behind the text and the layer over it, and how far down the
    /// sheet's content the objects reach.
    pub(super) fn float_layers(&self, colors: &PageColors, window: &Window, cx: &mut Context<Self>) -> (Option<AnyElement>, Option<AnyElement>, f32) {
        let floats = &self.sheet.floats;
        if floats.placed.is_empty() {
            return (None, None, 0.0);
        }
        let doc = self.editor.rich();
        let zoom = self.zoom;
        let scale = PX_PER_POINT * zoom;
        let l = doc.page_layout;
        let reach = floats.total.max(floats.bottom);
        // A layer over the paper (or the continuous column) that clips what
        // runs off it. Its origin is the paper's corner; boxes are in the
        // content's coordinates.
        let (dx, dy) = match self.mode {
            ViewMode::Page => (l.margin_left_points as f32 * scale, l.margin_top_points as f32 * scale),
            ViewMode::Continuous => (32. * zoom, 32. * zoom),
        };
        let layer = || match self.mode {
            // Inside the paper's 1 px border, which its size counts.
            ViewMode::Page => {
                let height = (l.height_points as f32 * scale - 2.0).max(reach + dy + l.margin_bottom_points as f32 * scale);
                div().absolute().left(px(-dx)).top(px(-dy)).w(px(l.width_points as f32 * scale - 2.0)).h(px(height))
            }
            ViewMode::Continuous => div().absolute().left(px(-dx)).right(px(-dx)).top(px(-dy)).h(px(reach + 2.0 * dy)),
        };
        let shown = self.shown_floats();
        let mut behind = Vec::new();
        let mut front = Vec::new();
        for (rank, placed) in shown.iter().enumerate() {
            let float = &doc.floats[placed.index];
            // Text on an object judges its colors against what is painted under it.
            let element = self.float_element(float, placed, &shown[..rank], colors, scale, window, cx);
            let element = div().absolute().left(px(placed.x + dx)).top(px(placed.y + dy)).w(px(placed.w)).h(px(placed.h)).child(element).into_any_element();
            if float.behind_text { behind.push(element) } else { front.push(element) }
        }
        let wrap = |children: Vec<AnyElement>| (!children.is_empty()).then(|| layer().overflow_hidden().children(children).into_any_element());
        (wrap(behind), wrap(front), floats.bottom)
    }

    /// One object: its shapes in order, each with its fill, line, picture and text.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn float_element(&self, float: &FloatingObject, placed: &Placed, beneath: &[&Placed], colors: &PageColors, scale: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let doc = self.editor.rich();
        let mut shapes = Vec::with_capacity(float.shapes.len());
        for (k, shape) in float.shapes.iter().enumerate() {
            let text_colors = shape.text.as_ref().map(|_| {
                // Text on its own fill, else on whatever is painted under it.
                let center = (placed.x + (shape.left_points + shape.width_points / 2.0) as f32 * scale, placed.y + (shape.top_points + shape.height_points / 2.0) as f32 * scale);
                let own = shape.fill.as_ref().and_then(fill_rgb);
                let under = || {
                    let mut found = float.shapes[..k].iter().rev().find(|s| covers(s, placed, center, scale)).and_then(|s| s.fill.as_ref().and_then(fill_rgb));
                    for other in beneath.iter().rev() {
                        if found.is_some() {
                            break;
                        }
                        found = doc.floats[other.index].shapes.iter().rev().find(|s| covers(s, other, center, scale)).and_then(|s| s.fill.as_ref().and_then(fill_rgb));
                    }
                    found
                };
                // On a fill the file sets, its text keeps the colors it sets,
                // as Word draws them, on every paper.
                own.or_else(under).map_or_else(|| colors.clone(), |rgb| PageColors { color_rule: crate::colors::ColorRule::AsAuthored, ..colors.on(rgb) })
            });
            shapes.push(self.shape_element(shape, scale, text_colors.as_ref(), window, cx));
        }
        div().relative().size_full().children(shapes).into_any_element()
    }

    fn shape_element(&self, shape: &DrawnShape, scale: f32, text_colors: Option<&PageColors>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let mut d = div()
            .absolute()
            .left(px(shape.left_points as f32 * scale))
            .top(px(shape.top_points as f32 * scale))
            .w(px(shape.width_points as f32 * scale))
            .h(px(shape.height_points as f32 * scale));
        if shape.rectangle {
            if let Some(fill) = &shape.fill {
                d = d.bg(background(fill));
            }
            if let Some(line) = &shape.line {
                d = d.border(line_px(line, scale)).border_color(hsla_of(&line.color)).when(line.dashed, |d| d.border_dashed());
            }
        } else if !shape.paths.is_empty() && (shape.fill.is_some() || shape.line.is_some()) {
            let paths = shape.paths.clone();
            let fill = shape.fill.as_ref().map(background);
            let line = shape.line.clone();
            d = d.child(canvas(|_, _, _| {}, move |bounds, _, window, _| paint_paths(bounds.origin, scale, &paths, fill, line.as_ref(), window)).absolute().top_0().left_0().size_full());
        }
        if let Some(image) = shape.picture_id.as_ref().and_then(|id| self.images.get(id)) {
            d = d.child(img(ImageSource::Image(image.clone())).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Fill));
        }
        if let (Some(text), Some(colors)) = (&shape.text, text_colors) {
            let [left, top, right, bottom] = text.insets_points.map(|v| px(v as f32 * scale));
            // A box's paragraphs are drawn, not edited: they stay out of the
            // layouts clicks, the caret and the input method look at.
            let was = self.measuring.replace(true);
            let mut collapse = px(0.);
            let mut blocks = Vec::with_capacity(text.blocks.len());
            for block in &text.blocks {
                let (element, after) = self.block_element(block, BreakHint::default(), collapse, colors, window, cx);
                blocks.push(element);
                collapse = after;
            }
            self.measuring.set(was);
            d = d.child(
                v_flex()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .pl(left)
                    .pt(top)
                    .pr(right)
                    .pb(bottom)
                    // Word hides what does not fit a box of fixed size.
                    .when(!text.grows, |d| d.overflow_hidden())
                    // Auto margins centre or lower the text only where it
                    // fits: text taller than its box starts at the top and
                    // what does not fit is hidden at the foot, as in Word.
                    .child(v_flex().w_full().flex_none().children(blocks).map(|d| match text.anchor {
                        TextAnchor::Top => d,
                        TextAnchor::Middle => d.my_auto(),
                        TextAnchor::Bottom => d.mt_auto(),
                    })),
            );
        }
        d.into_any_element()
    }
}

/// Whether a shape of a placed object covers a point of the sheet.
fn covers(shape: &DrawnShape, placed: &Placed, (x, y): (f32, f32), scale: f32) -> bool {
    let left = placed.x + shape.left_points as f32 * scale;
    let top = placed.y + shape.top_points as f32 * scale;
    x >= left && x <= left + shape.width_points as f32 * scale && y >= top && y <= top + shape.height_points as f32 * scale
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_drawingml_gradient_angle_turns_into_css() {
        let stop = |at: f64, rgb: &str| (at, ShapeColor { rgb: rgb.into(), alpha: 1.0 });
        // DrawingML's 90 degrees runs top to bottom: CSS's 180.
        let fill = ShapeFill::Gradient { angle_degrees: 90.0, stops: vec![stop(0.0, "000000"), stop(1.0, "ffffff")] };
        let _ = background(&fill);
        assert_eq!(fill_rgb(&fill), Some([0, 0, 0]));
        assert_eq!(fill_rgb(&ShapeFill::Solid(ShapeColor { rgb: "4472c4".into(), alpha: 0.2 })), None);
    }

    #[::core::prelude::v1::test]
    fn a_shape_covers_the_points_inside_it() {
        let shape = DrawnShape { left_points: 10.0, top_points: 0.0, width_points: 20.0, height_points: 10.0, rectangle: true, paths: vec![], fill: None, line: None, picture_id: None, text: None };
        let placed = Placed { index: 0, x: 100.0, y: 50.0, w: 40.0, h: 20.0 };
        assert!(covers(&shape, &placed, (115.0, 55.0), 1.0));
        assert!(!covers(&shape, &placed, (105.0, 55.0), 1.0));
    }
}

/// The objects on the sheet headless, with real text shaping: where they
/// sit with only the blocks near the view drawn against every block drawn,
/// an object whose anchor block is a spacer, and the room kept for them.
#[cfg(all(test, target_os = "macos"))]
mod headless {
    use gpui_kit::*;

    use super::super::frame_tests::{draw, open_view, test_app};
    use super::Placed;
    use crate::sheet::Piece;
    use crate::view::{ViewMode, WordView};

    type Window = TestAppWindow<WordView>;

    fn corpus(name: &str) -> Vec<u8> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../markie-office/tests/fixtures/word-fidelity").join(name)).unwrap()
    }

    fn settle(app: &mut TestApp, window: &mut Window) {
        for _ in 0..200 {
            draw(app, window);
            if window.read(|v, _| v.sheet.slots.iter().all(|s| s.height.is_some())) {
                break;
            }
        }
        draw(app, window);
        draw(app, window);
    }

    fn scroll(app: &mut TestApp, window: &mut Window, y: f32) {
        window.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(-y))));
        draw(app, window);
        draw(app, window);
    }

    fn placed(window: &Window) -> Vec<Placed> {
        window.read(|v, _| v.sheet.floats.placed.clone())
    }

    fn open(app: &mut TestApp, name: &str, zoom: f32, mode: ViewMode, every: bool) -> Window {
        let mut window = open_view(app, &corpus(name), size(px(900.), px(240.)));
        window.update(|v, _, _| {
            v.draw_all = every;
            v.set_zoom(zoom);
            v.mode = mode;
        });
        settle(app, &mut window);
        window
    }

    #[::core::prelude::v1::test]
    fn objects_sit_where_drawing_every_block_puts_them() {
        for name in ["20-text-box.docx", "25-text-box-paragraphs.docx", "26-shapes.docx", "27-cover-page.docx", "28-pictures-front-behind.docx"] {
            for (zoom, mode) in [(1.5, ViewMode::Page), (2.0, ViewMode::Continuous)] {
                let mut app = test_app();
                let mut all = open(&mut app, name, zoom, mode, true);
                let mut lazy = open(&mut app, name, zoom, mode, false);
                let max = all.read(|v, _| f32::from(v.scroll.max_offset().y));
                assert!(!placed(&all).is_empty(), "{name}: objects are placed");
                for y in [0.0, max / 2.0, max] {
                    scroll(&mut app, &mut all, y);
                    scroll(&mut app, &mut lazy, y);
                    assert_eq!(placed(&lazy), placed(&all), "{name} at zoom {zoom} in {mode:?}, scrolled to {y}");
                    let rooms = |w: &Window| w.read(|v, _| v.sheet.floats.extra.clone());
                    assert_eq!(rooms(&lazy), rooms(&all), "{name}: the room kept above blocks");
                }
            }
        }
    }

    /// A long file with a text box in a paragraph on the first, the middle
    /// and the last of its pages: one kept clear of the text, one behind it
    /// and one over it, each a hand's width down from its paragraph.
    fn long_with_boxes(pages: usize) -> Vec<u8> {
        use markie_office::zip::{ZipEntry, write_zip};
        let filler = "Floating objects keep their place while the view lays out only the blocks near it, and the caret jumps far away.";
        let text_box = |id: usize, wrap: &str, behind: bool| {
            format!(
                r#"<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="{id}" behindDoc="{}" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>{}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>457200</wp:posOffset></wp:positionV><wp:extent cx="2743200" cy="914400"/><wp:effectExtent l="0" t="0" r="0" b="0"/>{wrap}<wp:docPr id="{id}" name="Box {id}"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="2743200" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="DDEEFF"/></a:solidFill><a:ln w="12700"><a:solidFill><a:srgbClr val="335577"/></a:solidFill></a:ln></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>Box {id}</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#,
                if behind { 1 } else { 0 },
                id * 457200,
            )
        };
        let mut body = String::new();
        for page in 0..pages {
            for line in 0..8 {
                let object = match (page, line) {
                    (0, 1) => text_box(1, "<wp:wrapTopAndBottom/>", false),
                    (p, 2) if p == pages / 2 => text_box(2, "<wp:wrapNone/>", true),
                    (p, 3) if p + 1 == pages => text_box(3, "<wp:wrapNone/>", false),
                    _ => String::new(),
                };
                body.push_str(&format!(r#"<w:p>{object}<w:r><w:t xml:space="preserve">{page}.{line} {filler} {filler}</w:t></w:r></w:p>"#));
            }
            if page + 1 < pages {
                body.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
            }
        }
        let ns = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape""#;
        let document = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {ns}><w:body>{body}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
        );
        let types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
        let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
        let entries = [ZipEntry::new("[Content_Types].xml", types), ZipEntry::new("_rels/.rels", rels), ZipEntry::new("word/document.xml", document)];
        write_zip(&entries, Default::default()).unwrap()
    }

    /// The objects in the view, each with where it sits on screen.
    fn on_screen(window: &Window) -> Vec<(usize, f32)> {
        window.read(|v, _| {
            let top = -f32::from(v.scroll.offset().y) - v.content_top();
            let height = f32::from(v.scroll.bounds().size.height);
            let shown: Vec<usize> = v.shown_floats().iter().map(|p| p.index).collect();
            let mut seen: Vec<(usize, f32)> = v.sheet.floats.placed.iter().filter(|p| p.y < top + height && p.y + p.h > top).map(|p| (p.index, p.y - top)).collect();
            for (index, _) in &seen {
                assert!(shown.contains(index), "object {index} is in the view and drawn: {shown:?}");
            }
            seen.sort_by_key(|s| s.0);
            seen
        })
    }

    fn same_screen(all: &Window, lazy: &Window, what: &str) {
        let (a, b) = (on_screen(all), on_screen(lazy));
        assert_eq!(a.iter().map(|s| s.0).collect::<Vec<_>>(), b.iter().map(|s| s.0).collect::<Vec<_>>(), "{what}: the same objects in view");
        for ((_, ya), (i, yb)) in a.iter().zip(&b) {
            assert!((ya - yb).abs() < 0.5, "{what}: object {i} at {yb} on screen where drawing every block puts it at {ya}");
        }
    }

    #[::core::prelude::v1::test]
    fn objects_hold_through_a_far_jump_and_a_change_of_mode() {
        let bytes = long_with_boxes(30);
        let mut app = test_app();
        // Opened, and jumped from, before every block is measured.
        let fresh = |app: &mut TestApp, every: bool| {
            let mut window = open_view(app, &bytes, size(px(900.), px(400.)));
            window.update(|v, _, _| v.draw_all = every);
            draw(app, &window);
            draw(app, &window);
            window
        };
        let mut all = fresh(&mut app, true);
        let mut lazy = fresh(&mut app, false);
        assert_eq!(lazy.read(|v, _| v.editor.rich().floats.len()), 3);
        assert!(lazy.read(|v, _| v.sheet.slots.iter().any(|s| s.height.is_none())), "still measuring");
        let mut seen = Vec::new();
        let mut step = |all: &mut Window, lazy: &mut Window, what: &str, change: &dyn Fn(&mut WordView, &mut gpui_kit::Window, &mut Context<WordView>)| {
            for window in [&mut *all, &mut *lazy] {
                window.update(|v, window, cx| change(v, window, cx));
                for _ in 0..4 {
                    draw(&mut app, window);
                }
            }
            same_screen(all, lazy, what);
            seen.extend(on_screen(lazy).into_iter().map(|s| s.0));
        };
        let jump = |at_end: bool| {
            move |v: &mut WordView, window: &mut gpui_kit::Window, cx: &mut Context<WordView>| {
                v.editor.move_to_document_edge(at_end, false);
                v.edited(window, cx);
            }
        };
        step(&mut all, &mut lazy, "a far jump to the end", &jump(true));
        // The caret into the middle page, over the object behind the text.
        let middle = |v: &mut WordView, window: &mut gpui_kit::Window, cx: &mut Context<WordView>| {
            let id = v.editor.rich().paragraphs[15 * 9 + 2].id.clone();
            v.editor.set_caret(markie_office::model::TextPosition { paragraph_id: id, offset: 0 }, false);
            v.edited(window, cx);
        };
        step(&mut all, &mut lazy, "a far jump to the middle", &middle);
        for mode in [ViewMode::Continuous, ViewMode::Page] {
            let switch = move |v: &mut WordView, _: &mut gpui_kit::Window, cx: &mut Context<WordView>| {
                v.mode = mode;
                cx.notify();
            };
            step(&mut all, &mut lazy, &format!("switched to {mode:?} at the middle"), &switch);
        }
        step(&mut all, &mut lazy, "a far jump back to the start", &jump(false));
        let zoom = |v: &mut WordView, _: &mut gpui_kit::Window, cx: &mut Context<WordView>| {
            v.set_zoom(1.5);
            cx.notify();
        };
        step(&mut all, &mut lazy, "a zoom step at the start", &zoom);
        seen.sort();
        seen.dedup();
        assert_eq!(seen, [0, 1, 2], "every object came into view on the way");
    }

    /// Continuous view: Page view draws an object with the page that holds
    /// its anchor, and builds that page whole (view_page.rs).
    #[::core::prelude::v1::test]
    fn an_object_draws_while_its_anchor_block_is_a_spacer() {
        let mut app = test_app();
        let mut window = open(&mut app, "27-cover-page.docx", 2.0, ViewMode::Continuous, false);
        // The caret's block is always laid out: put it at the end, away from the cover.
        window.update(|v, _, _| {
            let last = match v.editor.rich().blocks.last() {
                Some(markie_office::model::Block::Paragraph(id)) => id.clone(),
                other => panic!("{other:?}"),
            };
            v.editor.set_caret(markie_office::model::TextPosition { paragraph_id: last, offset: 0 }, false);
        });
        draw(&mut app, &window);
        // The byline box, near the foot of the cover, far below its anchor paragraph.
        let byline = window.read(|v, _| v.sheet.floats.placed.iter().copied().max_by(|a, b| a.y.total_cmp(&b.y)).unwrap());
        scroll(&mut app, &mut window, byline.y);
        window.read(|v, _| {
            let shown: Vec<usize> = v.shown_floats().iter().map(|p| p.index).collect();
            assert!(shown.contains(&byline.index), "the byline is drawn: {shown:?}");
            // Block 0 holds every anchor and is not built this frame.
            assert!(!v.sheet.floats.view.as_ref().is_some_and(|(view, spare)| view.start - spare < 40.0));
        });
        let plan = window.update(|v, window, _| v.plan_sheet(window));
        assert!(matches!(plan.first(), Some(Piece::Space(_))), "the anchor block is a spacer: {plan:?}");
    }

    /// Continuous view, where explicit breaks stand for pages. Page view
    /// draws the cover on its own page (`page_tests.rs`).
    #[::core::prelude::v1::test]
    fn a_cover_keeps_the_text_after_its_break_below_it_and_heights_stay_the_blocks_own() {
        let mut app = test_app();
        let window = open(&mut app, "27-cover-page.docx", 1.0, ViewMode::Continuous, true);
        window.read(|v, _| {
            let floats = &v.sheet.floats;
            // The cover's own seven objects; the eighth is on the next page.
            let lowest = floats.placed.iter().filter(|p| p.index < 7).map(|p| p.y + p.h).fold(0f32, f32::max);
            // The break-only paragraph (block 1) keeps the room that ends the cover.
            assert!(floats.extra[1] > 0.0, "{:?}", floats.extra);
            let tops = crate::sheet::tops(&v.sheet.slots);
            let room_before: f32 = floats.extra[..=1].iter().sum();
            assert!(tops[1] + room_before >= lowest - 0.5, "the break sits below the cover: {} < {lowest}", tops[1] + room_before);
            // The tab placed against the second page sits on it, though a
            // line break in a box left the file's breaks to the display reader.
            assert_eq!(floats.firsts, [0, 2]);
            let tab = floats.placed.iter().find(|p| p.index == 7).unwrap();
            let margin_top = v.editor.rich().page_layout.margin_top_points as f32 * crate::layout::PX_PER_POINT;
            let second = tops[2] + room_before - margin_top;
            assert!((tab.y - (second + 28.8 * crate::layout::PX_PER_POINT)).abs() < 0.5, "{} on a page from {second}", tab.y);
            // The text boxes' paragraphs are drawn, not laid out for clicks and the caret.
            let painted = v.painted.borrow();
            let doc = v.editor.rich();
            for float in &doc.floats {
                for block in float.shapes.iter().filter_map(|s| s.text.as_ref()).flat_map(|t| &t.blocks) {
                    if let markie_office::model::Block::Paragraph(id) = block {
                        assert!(!painted.contains_key(id), "box paragraph {id} is not in the caret's layouts");
                    }
                }
            }
        });
        // A measured height is the block's own: the room is counted on top of it.
        let mut bare = open(&mut app, "24-letter.docx", 1.0, ViewMode::Page, true);
        settle(&mut app, &mut bare);
        assert!(bare.read(|v, _| v.sheet.floats.extra.is_empty() && v.sheet.floats.placed.is_empty()));
    }

    #[::core::prelude::v1::test]
    fn an_inline_shape_sits_in_its_line_and_a_floating_picture_leaves_its_paragraph() {
        let mut app = test_app();
        let window = open(&mut app, "26-shapes.docx", 1.0, ViewMode::Page, true);
        window.read(|v, _| {
            let doc = v.editor.rich();
            let star = v.sheet.floats.placed.iter().find(|p| doc.floats[p.index].inline).unwrap();
            // Page view: the column the star's paragraph is in.
            let width = v.page_block_width(v.sheet.floats.anchors[star.index].unwrap());
            assert!((star.x - (width - star.w) / 2.0).abs() < 0.5, "centered like its paragraph: {} in {width}", star.x);
        });
        let window = open(&mut app, "28-pictures-front-behind.docx", 1.0, ViewMode::Page, true);
        window.read(|v, _| {
            // Pictures of floating objects are drawn with them, not in their paragraphs.
            assert!(v.sheet.pictures.is_empty(), "{:?}", v.sheet.pictures);
            assert_eq!(v.sheet.floats.placed.len(), 3);
        });
    }
}
