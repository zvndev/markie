//! The GPUI Word page view. Paragraphs are `FlowText` runs; their
//! `FlowLayout`s from the last frame answer every caret, click and IME
//! question. The document is one sheet, as in Electron.
//!
//! The engine is the only place a document changes: every edit goes through
//! `WordEditor`. This file owns pixels, focus, the platform input handler and
//! the composition (IME marked text), which is shown on screen and committed
//! to the engine once, when the input method finishes.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use markie_office::model::{Block, Format, ImageType, LineRule, NoteKind, Paragraph, RichDocument, Table, TextEffect, TextPosition};
use markie_office::rich_document::rich_image_bytes;

use crate::actions::{self, CONTEXT, WordCopy, WordCut, WordFind, WordPaste, WordRedo, WordSelectAll, WordUndo};
use crate::colors::{ColorRule, RunColor, paint_color};
use crate::commands::{available_commands, menu_commands, run_command};
use crate::editor::{Common, IncrementalEdit, Outcome, Tool, WordEditor};
use crate::icons;
use markie_office::model::RunFormat;
use crate::flow::{FlowAlign, FlowCopy, FlowDrop, FlowLayout, FlowLine, FlowLook, FlowObject, FlowRun, FlowStroke, FlowTab, FlowTabAlign, FlowText, FlowUnderline};
use crate::layout::{self, Alignment, BreakHint, DEFAULT_FONT, PX_PER_POINT};
use crate::sheet::{self, Piece, Slot};
use crate::text;

// iPad: the whole document as iOS's text input sees it (ios_input.rs).
#[cfg(any(target_os = "ios", test))]
#[path = "ios_input.rs"]
mod ios_input;
#[path = "view_word.rs"]
mod word;
// Page view's real pages (ENG-9525).
#[path = "view_page.rs"]
mod page;
pub(crate) use page::Meta as PageMeta;
// Text boxes, shapes and floating pictures at their anchors (ENG-9523).
#[path = "view_float.rs"]
mod float;
// The Word view headless, with real text: its frame cost (frame_tests.rs)
// and the sheet against every block drawn (sheet_tests.rs).
#[cfg(all(test, target_os = "macos"))]
#[path = "frame_tests.rs"]
mod frame_tests;
#[cfg(all(test, target_os = "macos"))]
#[path = "sheet_tests.rs"]
mod sheet_tests;
#[cfg(all(test, target_os = "macos"))]
#[path = "page_tests.rs"]
mod page_tests;
#[cfg(all(test, target_os = "macos"))]
#[path = "text_look_tests.rs"]
mod text_look_tests;

/// Page layout or one continuous sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    Page,
    Continuous,
}

/// Paper in the theme's colors (the default, as in Electron), or white paper whatever the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaperTone {
    Light,
    Theme,
}

#[derive(Clone, Debug)]
pub enum WordViewEvent {
    RenderFailed(String),
    /// The document, selection or view changed; the host refreshes its status.
    Changed,
    /// View > Actual Size: the host owns the shared document zoom.
    ZoomReset,
    /// The toolbar's zoom buttons stepped to this zoom.
    Zoom(f32),
    /// The toolbar's History button: the host shows the version history.
    History,
}

/// An open toolbar list.
#[derive(Clone, Debug)]
enum Picker {
    Style(Vec<(String, String)>),
    Font(Vec<String>),
    Colour,
}

/// Electron's toolbar text colours: label and hex, `None` for the document color.
const TEXT_COLOURS: [(&str, Option<&str>); 7] = [
    ("Default", None),
    ("Grey", Some("6b7280")),
    ("Red", Some("dc2626")),
    ("Orange", Some("ea580c")),
    ("Green", Some("16a34a")),
    ("Blue", Some("2563eb")),
    ("Purple", Some("7c3aed")),
];

/// IME marked text: shown in place of `start..end` until the input method
/// commits it, then applied to the engine as one edit.
#[derive(Clone, Debug)]
struct Composition {
    paragraph_id: String,
    start: usize,
    end: usize,
    text: String,
    /// The input method's caret or selection inside `text`, UTF-8.
    selected: Option<Range<usize>>,
}

/// A paragraph's text layouts from the last frame. Page view draws a
/// paragraph split across pages once per page, each copy clipped to its
/// slice: each copy keeps its own layout and clip.
#[derive(Clone, Default)]
struct Painted {
    copies: Vec<(FlowLayout, Option<page::Clip>)>,
}

impl Painted {
    /// Each copy's layout and the part of it on screen.
    fn visible(&self) -> impl Iterator<Item = (&FlowLayout, Bounds<Pixels>)> {
        self.copies.iter().filter_map(|(layout, clip)| {
            let bounds = layout.bounds();
            match clip.as_ref().map(|c| c.get()) {
                None => Some((layout, bounds)),
                Some(None) => None,
                Some(Some(clip)) => {
                    let shown = bounds.intersect(&clip);
                    (shown.size.height > px(0.) && shown.size.width > px(0.)).then_some((layout, shown))
                }
            }
        })
    }

    /// Where the caret before byte `index` is drawn, and how tall: in the copy that shows its line.
    fn caret(&self, index: usize) -> (Point<Pixels>, Pixels) {
        let mut first = None;
        for (layout, clip) in &self.copies {
            let (at, height) = layout.caret(index);
            let shown = match clip.as_ref().map(|c| c.get()) {
                None => true,
                Some(None) => false,
                Some(Some(clip)) => at.y + height / 2.0 >= clip.top() && at.y + height / 2.0 <= clip.bottom(),
            };
            if shown {
                return (at, height);
            }
            first.get_or_insert((at, height));
        }
        first.unwrap_or((Point::default(), px(16.)))
    }

    /// The byte index nearest a window point, in the copy nearest it.
    fn index_at(&self, position: Point<Pixels>) -> usize {
        let nearest = self.visible().min_by(|(_, a), (_, b)| distance(*a, position).partial_cmp(&distance(*b, position)).unwrap_or(std::cmp::Ordering::Equal));
        match nearest.or_else(|| self.copies.first().map(|(l, _)| (l, l.bounds()))) {
            Some((layout, bounds)) => {
                let clamped = point(position.x.clamp(bounds.left(), bounds.right().max(bounds.left())), position.y.clamp(bounds.top(), (bounds.bottom() - px(1.)).max(bounds.top())));
                layout.index_at(clamped)
            }
            None => 0,
        }
    }

    fn line_edge(&self, index: usize, end: bool) -> usize {
        self.copies.first().map_or(index, |(layout, _)| layout.line_edge(index, end))
    }

    /// Whether a window y is inside a copy's clip: on screen, as drawn.
    fn shows(clip: &Option<page::Clip>, y: Pixels) -> bool {
        match clip.as_ref().map(|c| c.get()) {
            None => true,
            Some(None) => false,
            Some(Some(clip)) => y >= clip.top() && y <= clip.bottom(),
        }
    }

    /// The window y of the middle of the caret's line before byte `index`,
    /// in the copy that shows it; `None` when no copy does.
    fn shown_caret(&self, index: usize) -> Option<Pixels> {
        self.copies.iter().find_map(|(layout, clip)| {
            let (at, height) = layout.caret(index);
            let middle = at.y + height / 2.0;
            Self::shows(clip, middle).then_some(middle)
        })
    }

    /// The line the caret before byte `index` is on, and how many there are:
    /// every copy has the same lines.
    fn line_of(&self, index: usize) -> Option<(usize, usize)> {
        self.copies.first().and_then(|(layout, _)| layout.line_of(index))
    }

    /// The byte nearest `x` on line `number`, in the copy that shows the line
    /// (a later page's, for a paragraph split across pages), else the first.
    /// `x` is from the left of the copy `from` measures it against, or in
    /// the window when `from` is `None`.
    fn index_on_line(&self, number: usize, x: Pixels, from: Option<Pixels>) -> Option<usize> {
        let shown = self.copies.iter().find_map(|(layout, clip)| layout.line_middle(number).filter(|&y| Self::shows(clip, y)).map(|y| (layout, y)));
        let (layout, y) = shown.or_else(|| self.copies.first().and_then(|(layout, _)| layout.line_middle(number).map(|y| (layout, y))))?;
        let x = from.map_or(x, |left| layout.bounds().left() + (x - left));
        Some(layout.index_at(point(x, y)))
    }

    /// The left edge of the copy that shows the caret before byte `index`.
    fn caret_copy_left(&self, index: usize) -> Option<Pixels> {
        self.copies.iter().find_map(|(layout, clip)| {
            let (at, height) = layout.caret(index);
            Self::shows(clip, at.y + height / 2.0).then(|| layout.bounds().left())
        })
    }

    /// The first copy's layout: the only one outside Page view's split blocks.
    #[cfg(test)]
    pub(crate) fn layout(&self) -> &FlowLayout {
        &self.copies[0].0
    }

    /// The boxes a byte range's selection fills, in each copy, clipped to
    /// the part of it on screen: iOS draws its handles and menu by them.
    fn selection_rects(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
        self.visible()
            .flat_map(|(layout, shown)| {
                layout.selection_rects(range.clone()).into_iter().filter_map(move |rect| {
                    let rect = rect.intersect(&shown);
                    (rect.size.height > px(0.)).then_some(rect)
                })
            })
            .collect()
    }
}

/// How far a point is from a box, vertically first.
fn distance(bounds: Bounds<Pixels>, position: Point<Pixels>) -> (Pixels, Pixels) {
    let dy = if position.y < bounds.top() { bounds.top() - position.y } else if position.y > bounds.bottom() { position.y - bounds.bottom() } else { px(0.) };
    let dx = if position.x < bounds.left() { bounds.left() - position.x } else if position.x > bounds.right() { position.x - bounds.right() } else { px(0.) };
    (dy, dx)
}

/// The document a sheet's blocks were read from: its generation, where its
/// paragraphs live, and the Original view.
type DocKey = (u64, usize, bool);
/// What every block height depends on outside the document: zoom, mode,
/// and in Page view the page's width and side margins, which a paper or
/// orientation change moves without touching any block.
type LookKey = (u32, ViewMode, [u64; 3]);

/// How deep tables inside table cells are drawn.
pub(crate) const MAX_TABLE_DEPTH: usize = 8;

/// What the view knows of each block of the sheet (sheet.rs), kept from
/// frame to frame.
#[derive(Default)]
struct SheetState {
    doc: Option<DocKey>,
    look: Option<LookKey>,
    /// The `WordEditor::structure_generation` and `text_seq` this sheet reflects,
    /// so in-place run-text edits only re-hash the touched blocks.
    last_structure: Option<u64>,
    last_text_seq: u64,
    /// The width of the sheet's content the heights were measured at.
    width: Option<f32>,
    slots: Vec<Slot>,
    /// Each block's page-break hint, and the space the block above it left
    /// below itself, which its space before collapses with.
    hints: Vec<BreakHint>,
    collapse: Vec<Pixels>,
    /// The block each paragraph is in, in the body or a table cell.
    block_of: HashMap<String, usize>,
    /// The pictures on each paragraph, as indices into the document's, in order.
    pictures: HashMap<String, Vec<usize>>,
    /// The sheet's blocks: the document's, then its footnotes' and endnotes'
    /// paragraphs, which Word sets at the page foot and the end.
    blocks: Vec<Block>,
    /// The note paragraphs a separator rule is drawn above: the first footnote's and the first endnote's.
    rules: HashSet<String>,
    /// Page view: the footnotes set at the foot of their marks' pages, and
    /// the bytes of the marks in each paragraph block (view_page.rs).
    footnotes: Vec<page::FootRef>,
    marks: HashMap<usize, Vec<usize>>,
    /// Paragraphs that draw a drop cap, with the drop cap's own paragraph,
    /// which then draws nothing itself.
    drops: HashMap<String, String>,
    dropped: HashSet<String>,
    /// This frame's caret block, and the first block of the text laid out
    /// around it when it is far from the view and about to be revealed.
    caret: Option<usize>,
    cover: Option<usize>,
    /// The blocks last frame measured out of the flow, and the size each counted as.
    floated: Vec<(usize, f32)>,
    /// What the continuous column's width follows besides the zoom: the
    /// window's width, the outline, the tool panel and the scrollbar.
    frame: Option<Frame>,
    /// Where the floating objects sit, and the room they keep (view_float.rs).
    floats: float::Floats,
    /// After a switch from Page view: the block the view held, how far down
    /// it as a share of its height, and how far below the view's top that
    /// point sat. Held again once the first frame measured every block.
    switched: Option<(usize, f32, f32)>,
}

/// The window's width, the outline, the tool panel and the scrollbar.
type Frame = (u32, bool, bool, bool);

/// The heights a frame's blocks were laid out at: (block, width, height),
/// with the keys the frame was drawn under.
#[derive(Default)]
struct Measured {
    keys: Option<(DocKey, LookKey)>,
    /// In Page view each block also reports where it may break (view_page.rs).
    blocks: Vec<Report>,
}

/// A block's measure: its index, width, height and, in Page view, its
/// breaks, where its footnotes' marks' lines end, and where a table's rows
/// may break inside them.
type Report = (usize, f32, f32, Option<Rc<[f32]>>, Option<Rc<[(usize, f32)]>>, Option<Rc<[f32]>>);

/// What bringing the sheet up to date found (`sync_sheet`).
struct Synced {
    /// The document or the look changed, and the blocks were read again.
    changed: bool,
    look_changed: bool,
    /// Last frame measured a height (or in Page view, a break) that moved.
    measured: bool,
    /// The continuous column changed width under its blocks.
    resized: bool,
    old_frame: Option<Frame>,
    frame: Frame,
    /// A zoom step that scales every height.
    scaled: bool,
    old_look: Option<LookKey>,
}

/// The text-field inputs of the tool panel.
pub(crate) struct Inputs {
    pub font_family: Entity<InputState>,
    pub font_size: Entity<InputState>,
    pub color: Entity<InputState>,
    pub rows: Entity<InputState>,
    pub columns: Entity<InputState>,
    pub link: Entity<InputState>,
    pub margins: [Entity<InputState>; 4],
    pub before: Entity<InputState>,
    pub after: Entity<InputState>,
    pub author: Entity<InputState>,
    pub comment_author: Entity<InputState>,
    pub comment_text: Entity<InputState>,
    pub find: Entity<InputState>,
    pub replace: Entity<InputState>,
}

#[derive(Clone)]
pub(crate) struct PageColors {
    pub paper: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub link: Hsla,
    pub selection: Hsla,
    pub rule: Hsla,
    pub rgb: [u8; 3],
    /// Light Paper draws authored colors as Word does; other paper keeps them readable.
    pub color_rule: ColorRule,
}

impl PageColors {
    /// An authored run, border or marker color as this paper paints it.
    pub(crate) fn authored(&self, hex: &str) -> Option<RunColor> {
        paint_color(hex, self.rgb, self.color_rule)
    }

    /// The colors on a shaded paragraph or cell: authored colors are judged
    /// against the fill, and automatic text turns white on a dark fill, as
    /// Word draws it.
    pub(crate) fn on(&self, fill: [u8; 3]) -> PageColors {
        PageColors { rgb: fill, text: auto_text(fill, self.text), ..self.clone() }
    }
}

/// Word's automatic text color on a fill: black, or white on a dark fill.
fn auto_text(fill: [u8; 3], page_text: Hsla) -> Hsla {
    let white = crate::colors::contrast_ratio([255, 255, 255], fill);
    let black = crate::colors::contrast_ratio([0, 0, 0], fill);
    if white > black {
        rgb(0xffffff).into()
    } else if crate::colors::contrast_ratio(hsla_rgb(page_text), fill) >= crate::colors::ADAPTED_RUN_CONTRAST {
        page_text
    } else {
        rgb(0x000000).into()
    }
}

/// `.docs-word-outline`'s width.
const OUTLINE_WIDTH: f32 = 165.;
/// The outline's buttons take `font: inherit`, so their line height is
/// Tailwind preflight's `line-height: 1.5` on `html`, as is the label's.
const OUTLINE_LINE_HEIGHT: f32 = 1.5;

pub struct WordView {
    /// The document's own embedded fonts: the family name its runs use
    /// (lower case) to the private name that font was loaded under.
    pub embedded_fonts: std::collections::HashMap<String, String>,
    pub editor: WordEditor,
    pub(crate) focus: FocusHandle,
    scroll: ScrollHandle,
    pub mode: ViewMode,
    pub outline: bool,
    /// The host keeps versions of this document: the toolbar shows
    /// Electron's History button (`onHistory`).
    pub history: bool,
    pub zoom: f32,
    pub paper: PaperTone,
    pub(crate) tool: Option<Tool>,
    menu_suspended: bool,
    pub(crate) inputs: Inputs,
    pub(crate) find_index: usize,
    pub(crate) find_receipt: Option<String>,
    /// The person has read what stays as it is in this file.
    locked_note_closed: bool,
    _find_subscriptions: [Subscription; 2],
    /// The toolbar's font-size field (Electron's `<input type=number>`).
    size_field: Entity<InputState>,
    _size_sub: Subscription,
    /// Layouts being built by this render, and the ones the last frame painted.
    building: RefCell<HashMap<String, Painted>>,
    painted: Rc<RefCell<HashMap<String, Painted>>>,
    composition: Option<Composition>,
    dragging: bool,
    /// Where the scrollbar thumb was grabbed, while it is dragged.
    thumb_drag: Rc<Cell<Option<f32>>>,
    thumb_hover: Rc<Cell<bool>>,
    goal_x: Option<Pixels>,
    reveal: Rc<Cell<bool>>,
    /// The reveal's own state across frames (sheet.rs): how far around a far
    /// caret to lay out, where that text started this frame, and the block a
    /// reveal last scrolled to.
    reveal_reach: Rc<Cell<f32>>,
    reveal_cover: Rc<Cell<Option<f32>>>,
    revealed: Rc<Cell<Option<usize>>>,
    images: HashMap<String, Arc<Image>>,
    /// The toolbar's width last frame, for moving groups into More.
    toolbar_width: Rc<Cell<f32>>,
    overflow_open: bool,
    picker: Option<(Picker, Point<Pixels>)>,
    /// iPad: where each paragraph sits in the text iOS's input system sees.
    #[cfg(target_os = "ios")]
    ios_doc: RefCell<ios_input::WordMap>,
    /// Which blocks a frame draws and how tall the rest are (sheet.rs).
    sheet: SheetState,
    /// Set while building a block laid out hidden only to measure it: its
    /// paragraphs are not on the page for clicks, carets and the input method.
    measuring: Cell<bool>,
    measured: Rc<RefCell<Measured>>,
    /// Page view's pages (view_page.rs), and while a block is built for a
    /// page: the clip of the copy being built, what collects where the block
    /// may break (and a table's lines in its cells), the rows a table's
    /// slice draws, and the header or footer whose paragraphs are drawn.
    page: page::PageState,
    clip: RefCell<Option<page::Clip>>,
    probe: RefCell<Option<Rc<page::Probe>>>,
    cell_lines: RefCell<Option<Rc<page::Probe>>>,
    rows_window: RefCell<Option<page::RowWindow>>,
    story: RefCell<Option<Rc<HashMap<String, Paragraph>>>>,
    /// The document `images` was decoded from.
    images_key: Option<(u64, usize)>,
    /// Tests compare the sheet against every block drawn.
    #[cfg(test)]
    pub(crate) draw_all: bool,
    /// The most blocks a frame has drawn since a test last reset it.
    #[cfg(test)]
    pub(crate) most_drawn: usize,
}

impl EventEmitter<WordViewEvent> for WordView {}

impl Focusable for WordView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn hsla_rgb(color: Hsla) -> [u8; 3] {
    let rgba = color.to_rgb();
    [(rgba.r * 255.0).round() as u8, (rgba.g * 255.0).round() as u8, (rgba.b * 255.0).round() as u8]
}

fn rgb_hsla([r, g, b]: [u8; 3]) -> Hsla {
    rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32).into()
}

/// Word's custom tab stops as the flow lays them out, in pixels.
fn word_tab_stops(stops: &[markie_office::model::TabStop], scale: f32) -> Vec<FlowTab> {
    use markie_office::model::{TabAlign, TabLeader};
    stops
        .iter()
        .map(|stop| FlowTab {
            x: px(stop.position_points as f32 * scale),
            align: match stop.align {
                TabAlign::Left => FlowTabAlign::Left,
                TabAlign::Center => FlowTabAlign::Center,
                TabAlign::Right => FlowTabAlign::Right,
                TabAlign::Decimal => FlowTabAlign::Decimal,
            },
            leader: stop.leader.map(|leader| match leader {
                TabLeader::Dot => '.',
                TabLeader::Hyphen => '-',
                TabLeader::Underscore | TabLeader::Heavy => '_',
                TabLeader::MiddleDot => '\u{b7}',
            }),
        })
        .collect()
}

fn flow_align(alignment: Alignment) -> FlowAlign {
    match alignment {
        Alignment::Center => FlowAlign::Center,
        Alignment::Right => FlowAlign::Right,
        Alignment::Justify => FlowAlign::Justify,
        Alignment::Left => FlowAlign::Left,
    }
}

/// A right-to-left paragraph starts at the right: its left and right
/// alignments are mirrored, as LibreOffice reads Word's `w:jc` there.
fn rtl_align(alignment: Alignment) -> FlowAlign {
    match alignment {
        Alignment::Left => FlowAlign::Right,
        Alignment::Right => FlowAlign::Left,
        other => flow_align(other),
    }
}

/// Word's underline kinds (`w:u`), in `color`.
fn word_underline(kind: &str, color: Hsla) -> Option<FlowUnderline> {
    use FlowStroke::*;
    let (stroke, heavy, double, words) = match kind {
        "none" => return None,
        "words" => (Solid, false, false, true),
        "double" => (Solid, false, true, false),
        "thick" => (Solid, true, false, false),
        "dotted" => (Dotted, false, false, false),
        "dottedHeavy" => (Dotted, true, false, false),
        "dash" => (Dash, false, false, false),
        "dashedHeavy" => (Dash, true, false, false),
        "dashLong" => (LongDash, false, false, false),
        "dashLongHeavy" => (LongDash, true, false, false),
        "dotDash" => (DotDash, false, false, false),
        "dashDotHeavy" => (DotDash, true, false, false),
        "dotDotDash" => (DotDotDash, false, false, false),
        "dashDotDotHeavy" => (DotDotDash, true, false, false),
        "wave" => (Wavy, false, false, false),
        "wavyHeavy" => (Wavy, true, false, false),
        "wavyDouble" => (Wavy, false, true, false),
        _ => (Solid, false, false, false),
    };
    Some(FlowUnderline { stroke, color, heavy, double, words })
}

/// Word's text effects as LibreOffice draws them (vcl's special text): a
/// shadow is a light gray copy down and right (black under light text); an
/// outline is the letters drawn around in their color and filled with the
/// paper; emboss and imprint turn black text to the paper's color over a
/// copy down and right, or up and left. `color` is the run's, and becomes
/// the fill.
fn effect_copies(effect: TextEffect, color: &mut Hsla, paper: Hsla, size: Pixels) -> Vec<FlowCopy> {
    let dark = color.l < 0.2;
    let light = color.l > 0.9;
    let step = (size / 20.0).max(px(1.));
    // LibreOffice draws an outline's copies one device pixel out.
    let thin = (size / 40.0).max(px(0.5));
    let shadow = |d: Pixels| FlowCopy { offset: point(d, d), color: if dark { hsla(0., 0., 0.75, 1.) } else { black() } };
    let ink = *color;
    let zero = px(0.);
    let ring = |o: Pixels| -> Vec<FlowCopy> {
        [(-o, -o), (o, o), (-o, zero), (-o, o), (zero, o), (zero, -o), (o, -o), (o, zero)].into_iter().map(|(x, y)| FlowCopy { offset: point(x, y), color: ink }).collect()
    };
    match effect {
        TextEffect::Shadow => vec![shadow(step)],
        TextEffect::Outline => {
            *color = paper;
            ring(thin)
        }
        TextEffect::OutlineShadow => {
            *color = paper;
            let mut copies = vec![shadow(step + thin)];
            copies.extend(ring(thin));
            copies
        }
        TextEffect::Emboss | TextEffect::Imprint => {
            let d = if effect == TextEffect::Emboss { thin } else { -thin };
            let relief = if dark || light { black() } else { hsla(0., 0., 0.75, 1.) };
            if dark {
                *color = paper;
            }
            vec![FlowCopy { offset: point(d, d), color: relief }]
        }
    }
}

/// Where the caret before byte `index` is drawn, in window coordinates.
fn caret_point(painted: &Painted, index: usize) -> Point<Pixels> {
    painted.caret(index).0
}

/// The byte index nearest a window point.
fn index_at(painted: &Painted, position: Point<Pixels>) -> usize {
    painted.index_at(position)
}

impl WordView {
    pub fn new(editor: WordEditor, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |placeholder: &str| {
            let placeholder = placeholder.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let inputs = Inputs {
            font_family: input("Inherited font"),
            font_size: input("Auto"),
            color: input("Hex, for example C00000"),
            rows: input("2"),
            columns: input("2"),
            link: input("https://example.com"),
            margins: [input("Top"), input("Bottom"), input("Left"), input("Right")],
            before: input("0"),
            after: input("8"),
            author: input("Revision author"),
            comment_author: input("Comment author"),
            comment_text: input("Comment on the selected paragraph"),
            find: input("Case-sensitive text"),
            replace: input("Replacement text"),
        };
        let find = cx.subscribe(&inputs.find, |this: &mut WordView, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.find_index = 0;
                this.find_receipt = None;
                cx.notify();
            }
        });
        let replace = cx.subscribe(&inputs.replace, |this: &mut WordView, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.find_receipt = None;
                cx.notify();
            }
        });
        let mode = if editor.is_docx() { ViewMode::Page } else { ViewMode::Continuous };
        let size_field = cx.new(|cx| InputState::new(window, cx).placeholder("Auto"));
        // As Electron's onChange: a valid size applies as it is typed.
        let size_sub = cx.subscribe_in(&size_field, window, |this: &mut WordView, field, ev: &InputEvent, window, cx| {
            if !matches!(ev, InputEvent::Change) || !field.read(cx).focus_handle(cx).is_focused(window) {
                return;
            }
            if let Some(points) = parse_size(field.read(cx).value().as_ref()) {
                if this.editor.selection_format().font_size_points.value() != Some(&Some(points)) {
                    this.set_size(points, window, cx);
                }
            }
        });
        WordView {
            editor,
            focus: cx.focus_handle(),
            embedded_fonts: Default::default(),
            scroll: ScrollHandle::new(),
            mode,
            outline: false,
            history: false,
            zoom: 1.0,
            paper: PaperTone::Theme,
            tool: None,
            menu_suspended: false,
            inputs,
            find_index: 0,
            find_receipt: None,
            locked_note_closed: false,
            _find_subscriptions: [find, replace],
            size_field,
            _size_sub: size_sub,
            building: RefCell::new(HashMap::new()),
            painted: Rc::new(RefCell::new(HashMap::new())),
            composition: None,
            dragging: false,
            thumb_drag: Rc::new(Cell::new(None)),
            thumb_hover: Rc::new(Cell::new(false)),
            goal_x: None,
            reveal: Rc::new(Cell::new(false)),
            reveal_reach: Rc::new(Cell::new(1.0)),
            reveal_cover: Rc::new(Cell::new(None)),
            revealed: Rc::new(Cell::new(None)),
            images: HashMap::new(),
            toolbar_width: Rc::new(Cell::new(0.0)),
            overflow_open: false,
            picker: None,
            #[cfg(target_os = "ios")]
            ios_doc: RefCell::default(),
            sheet: SheetState::default(),
            measuring: Cell::new(false),
            measured: Rc::default(),
            page: page::PageState::default(),
            clip: RefCell::new(None),
            probe: RefCell::new(None),
            cell_lines: RefCell::new(None),
            rows_window: RefCell::new(None),
            story: RefCell::new(None),
            images_key: None,
            #[cfg(test)]
            draw_all: false,
            #[cfg(test)]
            most_drawn: 0,
        }
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom.clamp(0.5, 2.0);
    }

    /// Something changed: repaint, tell the host, and refresh IME geometry.
    pub(crate) fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.invalidate_character_coordinates();
        cx.emit(WordViewEvent::Changed);
        cx.notify();
    }

    pub(crate) fn edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.reveal.set(true);
        self.changed(window, cx);
    }

    // ----- commands -------------------------------------------------------

    pub fn command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition();
        match id {
            "find" => self.open_tool(Tool::Find, window, cx),
            "view-page" => self.mode = ViewMode::Page,
            "view-continuous" => self.mode = ViewMode::Continuous,
            "view-outline" => self.outline = !self.outline,
            // Kirby's choice: paper follows the theme, as in Electron, with
            // white paper one menu item away.
            "view-light-paper" => self.paper = if self.paper == PaperTone::Light { PaperTone::Theme } else { PaperTone::Light },
            "view-zoom-reset" => {
                self.zoom = 1.0;
                cx.emit(WordViewEvent::ZoomReset);
            }
            _ => match run_command(&mut self.editor, id) {
                Outcome::Open(tool) => self.open_tool(tool, window, cx),
                Outcome::Done | Outcome::Ignored => {}
            },
        }
        self.edited(window, cx);
    }

    /// A View menu item that reached the app without the page's focus
    /// (`actions::route_view_commands`). Ignored while a dialog holds the
    /// menus, as the page's own handlers are.
    pub fn view_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.menu_suspended && actions::VIEW_COMMANDS.contains(&id) {
            self.command(id, window, cx);
        }
    }

    pub fn set_menu_suspended(&mut self, suspended: bool, cx: &mut Context<Self>) {
        if self.menu_suspended != suspended {
            self.menu_suspended = suspended;
            cx.notify();
        }
    }

    pub fn palette_commands(&self) -> Vec<&'static str> {
        if self.tool.is_some() {
            return Vec::new();
        }
        let mut commands = available_commands(&self.editor);
        commands.push("find");
        commands
    }

    // ----- composition and display text ----------------------------------

    fn commit_composition(&mut self) {
        if let Some(composition) = self.composition.take() {
            self.commit(composition, None);
        }
    }

    fn commit(&mut self, composition: Composition, text: Option<&str>) {
        let text = text.unwrap_or(&composition.text).to_string();
        let start = TextPosition { paragraph_id: composition.paragraph_id.clone(), offset: composition.start };
        let end = TextPosition { paragraph_id: composition.paragraph_id, offset: composition.end };
        if text.is_empty() && composition.start == composition.end {
            self.editor.select(start.clone(), start);
            return;
        }
        self.editor.commit_composition(start, end, &text);
    }

    /// The text shown for a paragraph: the engine's, the original's in the
    /// Original view, with any marked text spliced in.
    fn display_text(&self, paragraph: &Paragraph) -> String {
        let shown = self.editor.shown_text_str(paragraph);
        match &self.composition {
            Some(c) if c.paragraph_id == paragraph.id && c.end <= shown.len() => format!("{}{}{}", &shown[..c.start], c.text, &shown[c.end..]),
            _ => shown.to_string(),
        }
    }

    fn focus_display(&self) -> String {
        self.editor.paragraph(&self.editor.focus.paragraph_id).map(|p| self.display_text(p)).unwrap_or_default()
    }

    /// The caret or selection inside the focus paragraph, in display bytes.
    fn display_selection(&self) -> Range<usize> {
        if let Some(c) = &self.composition {
            let selected = c.selected.clone().unwrap_or(c.text.len()..c.text.len());
            return c.start + selected.start..c.start + selected.end;
        }
        let editor = &self.editor;
        if editor.is_cross() || editor.is_collapsed() {
            return editor.focus.offset..editor.focus.offset;
        }
        let (start, end) = editor.ordered();
        start.offset..end.offset
    }

    fn display_caret(&self) -> usize {
        match &self.composition {
            Some(c) => c.start + c.selected.as_ref().map_or(c.text.len(), |r| r.end),
            None => self.editor.focus.offset,
        }
    }

    // ----- hit testing ----------------------------------------------------

    /// The text position under a window point, from the last painted frame.
    fn hit(&self, position: Point<Pixels>) -> Option<TextPosition> {
        let painted = self.painted.borrow();
        // The nearest copy; among those under the point, the smallest, as a
        // drop cap's letter is inside the paragraph it is drawn in.
        type Nearest<'a> = ((Pixels, Pixels, f32), &'a String, &'a FlowLayout, Bounds<Pixels>);
        let mut best: Option<Nearest> = None;
        for (id, item) in painted.iter() {
            for (layout, bounds) in item.visible() {
                let (dy, dx) = distance(bounds, position);
                let key = (dy, dx, f32::from(bounds.size.width) * f32::from(bounds.size.height));
                if best.as_ref().is_none_or(|(nearest, ..)| key < *nearest) {
                    best = Some((key, id, layout, bounds));
                }
            }
        }
        let (_, id, layout, bounds) = best?;
        let clamped = point(position.x.clamp(bounds.left(), bounds.right().max(bounds.left())), position.y.clamp(bounds.top(), (bounds.bottom() - px(1.)).max(bounds.top())));
        let offset = layout.index_at(clamped);
        Some(TextPosition { paragraph_id: id.clone(), offset })
    }

    fn focus_painted(&self) -> Option<Painted> {
        self.painted.borrow().get(&self.editor.focus.paragraph_id).cloned()
    }

    fn caret_window_point(&self) -> Option<(Point<Pixels>, Pixels)> {
        let painted = self.focus_painted()?;
        Some(painted.caret(self.display_caret()))
    }

    // ----- mouse ----------------------------------------------------------

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.commit_composition();
        let Some(position) = self.hit(event.position) else { return };
        self.goal_x = None;
        let text = self.editor.paragraph(&position.paragraph_id).map(|p| self.editor.shown_text_str(p).to_string()).unwrap_or_default();
        match event.click_count {
            2 => {
                let word = text::word_at(&text, position.offset);
                self.editor.select(
                    TextPosition { paragraph_id: position.paragraph_id.clone(), offset: word.start },
                    TextPosition { paragraph_id: position.paragraph_id, offset: word.end },
                );
            }
            n if n >= 3 => {
                self.editor.select(
                    TextPosition { paragraph_id: position.paragraph_id.clone(), offset: 0 },
                    TextPosition { paragraph_id: position.paragraph_id, offset: text.len() },
                );
            }
            _ => {
                // Links open with Cmd-click, or a plain click when nothing can be edited.
                if (event.modifiers.platform || !self.editor.can_mutate())
                    && let Some(target) = self.link_at(&position)
                {
                    cx.open_url(&target);
                    return;
                }
                self.editor.set_caret(position, event.modifiers.shift);
                self.dragging = true;
            }
        }
        self.changed(window, cx);
    }

    fn link_at(&self, position: &TextPosition) -> Option<String> {
        let paragraph = self.editor.paragraph(&position.paragraph_id)?;
        let mut offset = 0;
        paragraph.runs.iter().find_map(|run| {
            let from = offset;
            offset += run.text.len();
            (position.offset >= from && position.offset < offset).then(|| run.target.clone()).flatten()
        })
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.dragging = false;
            return;
        }
        if let Some(position) = self.hit(event.position)
            && position != self.editor.focus
        {
            self.editor.set_caret(position, true);
            self.changed(window, cx);
        }
    }

    // ----- keyboard -------------------------------------------------------

    fn move_vertical(&mut self, down: bool, extend: bool) {
        let Some((caret, line_height)) = self.caret_window_point() else { return };
        let x = *self.goal_x.get_or_insert(caret.x);
        let y = if down { caret.y + line_height * 1.5 } else { caret.y - line_height * 0.5 };
        // The text under the point, when it is on a line further along the
        // text. At a page's last line the point lands in the margin or the
        // gap, nearest the caret's own line: the next line is then the next
        // in the text, on the next page.
        let target = self.hit(point(x, y)).filter(|t| self.beyond_line(t, down)).or_else(|| self.adjacent_line(x, down));
        match target {
            Some(target) => self.editor.set_caret(target, extend),
            None => self.editor.move_to_document_edge(down, extend),
        }
    }

    /// Whether `target` is on another line than the caret's, further along
    /// the text when `down`, else further back, in the caret's own story:
    /// the footnotes at a page's foot, under its last line, are another, as
    /// in Word.
    fn beyond_line(&self, target: &TextPosition, down: bool) -> bool {
        let focus = &self.editor.focus;
        let (Some(at), Some(from)) = (self.editor.paragraph_index(&target.paragraph_id), self.editor.paragraph_index(&focus.paragraph_id)) else { return false };
        if !self.editor.story(&target.paragraph_id).flows_into(self.editor.story(&focus.paragraph_id)) {
            return false;
        }
        let (target_order, focus_order) = ((at, target.offset), (from, focus.offset));
        let further = if down { target_order > focus_order } else { target_order < focus_order };
        if !further || target.paragraph_id != focus.paragraph_id {
            return further;
        }
        let painted = self.painted.borrow();
        let line = |offset: usize| painted.get(&focus.paragraph_id).and_then(|p| p.line_of(offset)).map(|l| l.0);
        line(target.offset) != line(focus.offset)
    }

    /// The line after the caret's in the text, or before it: in the caret's
    /// paragraph, whose next line may be on the next page, else the first
    /// line of the next paragraph or the last of the one before. At `x`
    /// across the line, as near as it has text.
    fn adjacent_line(&self, x: Pixels, down: bool) -> Option<TextPosition> {
        let focus = &self.editor.focus;
        let painted = self.painted.borrow();
        if let Some(p) = painted.get(&focus.paragraph_id)
            && let Some((line, lines)) = p.line_of(focus.offset)
        {
            let next = if down { (line + 1 < lines).then_some(line + 1) } else { line.checked_sub(1) };
            if let Some(next) = next {
                // The same paragraph: across from the caret on its copy, though the next line's copy is in another column.
                let left = p.caret_copy_left(focus.offset);
                let offset = p.index_on_line(next, x, left)?;
                return Some(TextPosition { paragraph_id: focus.paragraph_id.clone(), offset });
            }
        }
        // The next or previous paragraph in the caret's story: the body and
        // its endnotes, the footnotes, or a text box.
        let other = self.editor.neighbor(&focus.paragraph_id, down)?;
        let end = self.editor.shown_text_str(other).len();
        let offset = match painted.get(&other.id).and_then(|p| p.line_of(0).map(|(_, lines)| (p, lines))) {
            Some((p, lines)) => p.index_on_line(if down { 0 } else { lines.saturating_sub(1) }, x, None).unwrap_or(if down { 0 } else { end }),
            None if down => 0,
            None => end,
        };
        Some(TextPosition { paragraph_id: other.id.clone(), offset })
    }

    fn move_line_edge(&mut self, end: bool, extend: bool) {
        let Some(painted) = self.focus_painted() else { return };
        let offset = painted.line_edge(self.editor.focus.offset, end);
        let paragraph_id = self.editor.focus.paragraph_id.clone();
        self.editor.set_caret(TextPosition { paragraph_id, offset }, extend);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) || self.composition.is_some() {
            return;
        }
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        if m.control {
            return;
        }
        let extend = m.shift;
        let vertical = matches!(keystroke.key.as_str(), "up" | "down");
        match keystroke.key.as_str() {
            "left" | "right" => {
                let forward = keystroke.key == "right";
                if m.platform {
                    self.move_line_edge(forward, extend);
                } else if m.alt {
                    self.editor.move_word(forward, extend);
                } else {
                    self.editor.move_horizontal(forward, extend);
                }
            }
            "up" | "down" => {
                let down = keystroke.key == "down";
                if m.platform {
                    self.editor.move_to_document_edge(down, extend);
                } else {
                    self.move_vertical(down, extend);
                }
            }
            "home" | "end" => self.move_line_edge(keystroke.key == "end", extend),
            "pageup" | "pagedown" => self.editor.move_to_document_edge(keystroke.key == "pagedown", extend),
            "backspace" => {
                if m.alt && self.editor.is_collapsed() {
                    self.editor.move_word(false, true);
                }
                self.editor.backspace();
            }
            "delete" => {
                if m.alt && self.editor.is_collapsed() {
                    self.editor.move_word(true, true);
                }
                self.editor.delete_forward();
            }
            "enter" => {
                if m.platform || m.alt {
                    return;
                }
                if m.shift {
                    self.editor.error = Some("Soft line breaks need source-safe inline editing and were not applied.".into());
                } else {
                    self.editor.split();
                }
            }
            "escape" if self.tool.is_some() => self.tool = None,
            _ => return,
        }
        cx.stop_propagation();
        let goal = self.goal_x;
        self.edited(window, cx);
        if vertical {
            self.goal_x = goal;
        }
    }

    fn on_copy(&mut self, _: &WordCopy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.editor.copy_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn on_cut(&mut self, _: &WordCut, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition();
        if let Some(text) = self.editor.cut() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        self.edited(window, cx);
    }

    fn on_paste(&mut self, _: &WordPaste, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition();
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.editor.paste(&text);
        }
        self.edited(window, cx);
    }

    fn on_select_all(&mut self, _: &WordSelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition();
        self.editor.select_all();
        self.changed(window, cx);
    }

    fn on_undo(&mut self, _: &WordUndo, window: &mut Window, cx: &mut Context<Self>) {
        self.composition = None;
        self.editor.undo();
        self.edited(window, cx);
    }

    fn on_redo(&mut self, _: &WordRedo, window: &mut Window, cx: &mut Context<Self>) {
        self.composition = None;
        self.editor.redo();
        self.edited(window, cx);
    }

    // ----- painting helpers -----------------------------------------------

    pub(crate) fn page_colors(&self, cx: &App) -> PageColors {
        let theme = cx.theme();
        match self.paper {
            PaperTone::Light => PageColors {
                paper: rgb(0xffffff).into(),
                text: rgb(0x1f2328).into(),
                muted: rgb(0x6b7280).into(),
                link: rgb(0x1a5fb4).into(),
                selection: hsla(0.58, 0.9, 0.55, 0.28),
                rule: rgb(0xd0d4da).into(),
                rgb: [255, 255, 255],
                // Kirby's call (ENG-9524): white paper draws the document's
                // own colors, as Word does on its white page.
                color_rule: ColorRule::AsAuthored,
            },
            PaperTone::Theme => PageColors {
                paper: theme.background,
                text: theme.foreground,
                muted: theme.muted_foreground,
                link: theme.link,
                selection: theme.selection,
                rule: theme.border,
                rgb: hsla_rgb(theme.background),
                color_rule: ColorRule::Readable,
            },
        }
    }

    /// The text runs of a paragraph, split where the selection and the marked
    /// text start and end.
    fn text_runs(&self, paragraph: &Paragraph, display: &mut String, colors: &PageColors) -> Vec<FlowRun> {
        let shown = self.editor.shown_text_str(paragraph);
        let runs = self.editor.shown_runs(paragraph);
        let runs_match_shown = {
            let mut at = 0usize;
            let mut matched = true;
            for r in runs {
                if !shown[at..].starts_with(&r.text) {
                    matched = false;
                    break;
                }
                at += r.text.len();
            }
            matched && at == shown.len()
        };
        // (length, run index) over the shown text.
        let base: Vec<(usize, Option<usize>)> = if runs_match_shown {
            runs.iter().enumerate().map(|(i, r)| (r.text.len(), Some(i))).collect()
        } else {
            vec![(shown.len(), None)]
        };
        let composition = self.composition.as_ref().filter(|c| c.paragraph_id == paragraph.id && c.end <= shown.len());
        let mut segments = match composition {
            Some(c) => crate::text::splice_segments(&base, c.start, c.end, c.text.len()),
            None => base.into_iter().map(|(len, run)| (len, run, false)).collect(),
        };
        segments.retain(|s| s.0 > 0);
        if segments.iter().map(|s| s.0).sum::<usize>() != display.len() {
            segments = vec![(display.len(), None, false)];
        }
        // Split at the selection.
        // On iOS, UIKit draws a selection inside the focus paragraph, with
        // its handles, from the input handler's geometry; drawing it here as
        // well would show two.
        // Across paragraphs too (ios_input.rs).
        let uikit_draws = cfg!(target_os = "ios");
        let selection = if self.composition.is_some() || uikit_draws { None } else { self.editor.selection_in(&paragraph.id) };
        let word = paragraph.display.word_defaults;
        let mut out = Vec::new();
        let mut at = 0;
        for (len, run, marked) in segments {
            let look = run.and_then(|i| runs.get(i)).map(|r| layout::run_look(r, paragraph));
            let mut cuts = vec![at, at + len];
            if let Some((a, b)) = selection {
                cuts.extend([a, b].into_iter().filter(|cut| *cut > at && *cut < at + len));
            }
            cuts.sort_unstable();
            for pair in cuts.windows(2) {
                let (from, to) = (pair[0], pair[1]);
                if to <= from {
                    continue;
                }
                let selected = selection.is_some_and(|(a, b)| from >= a && to <= b && a < b);
                let points = look.as_ref().map_or(layout::DEFAULT_SIZE_POINTS, |l| l.size_points);
                let rise = px(look.as_ref().map_or(0.0, |l| l.rise_points) as f32 * PX_PER_POINT * self.zoom);
                let size = px(points as f32 * PX_PER_POINT * self.zoom);
                let line_factor = look.as_ref().and_then(|l| l.font_family.as_deref()).and_then(layout::word_single_line);
                if look.as_ref().is_some_and(|l| l.hidden) {
                    // Word does not draw hidden text; it keeps its bytes for the caret.
                    let run = TextRun { color: transparent_black(), background_color: None, underline: None, strikethrough: None, ..self.text_run(to - from, look.as_ref(), marked, false, colors) };
                    out.push(FlowRun::new(run, px(0.1), rise, None));
                    continue;
                }
                if look.as_ref().is_some_and(|l| l.small_caps) {
                    // Lowercase letters draw as smaller capitals.
                    for (a, b, lower) in text::case_spans(&display[from..to]) {
                        let size = if lower { size * layout::SMALL_CAPS_SCALE as f32 } else { size };
                        out.push(self.flow_run(b - a, look.as_ref(), marked, selected, colors, (size, rise, line_factor), word));
                    }
                } else {
                    out.push(self.flow_run(to - from, look.as_ref(), marked, selected, colors, (size, rise, line_factor), word));
                }
                if look.as_ref().is_some_and(|l| l.caps || l.small_caps) {
                    let upper = text::upper_same_length(&display[from..to]);
                    display.replace_range(from..to, &upper);
                }
            }
            at += len;
        }
        out
    }

    /// A run as the flow paints it: its text run and, in a Word paragraph,
    /// Word's spacing, scale, kerning, underline kinds and text effects.
    /// `shape` is its size, baseline rise and single-line factor.
    #[allow(clippy::too_many_arguments)]
    fn flow_run(&self, len: usize, look: Option<&layout::RunLook>, marked: bool, selected: bool, colors: &PageColors, shape: (Pixels, Pixels, Option<f32>), word: bool) -> FlowRun {
        let (size, rise, line_factor) = shape;
        let mut run = self.text_run(len, look, marked, selected, colors);
        let mut flow = FlowLook::default();
        if let Some(look) = look.filter(|_| word) {
            flow.spacing = px(look.spacing_points as f32 * PX_PER_POINT * self.zoom);
            flow.scale = (look.scale_percent / 100.0) as f32;
            flow.kern = look.kern;
            if look.underline {
                let color = match look.underline_color.as_deref().and_then(|hex| colors.authored(hex)) {
                    Some(RunColor::Rgb(c)) => rgb_hsla(c),
                    Some(RunColor::PageText) => colors.text,
                    None => run.color,
                };
                flow.underline = word_underline(look.underline_kind.as_deref().unwrap_or("single"), color);
                if !marked {
                    run.underline = None;
                }
            }
            if let Some(effect) = look.effect {
                // Hollow and embossed letters show the ground under them: the
                // run's own highlight or shading, the paragraph's or cell's
                // fill, or the page.
                let ground = look.background.as_deref().and_then(crate::colors::parse_hex).unwrap_or(colors.rgb);
                flow.copies = effect_copies(effect, &mut run.color, rgb_hsla(ground), size);
            }
        }
        FlowRun { run, size, rise, line_factor, look: flow }
    }

    /// What sits in a paragraph's lines without taking its bytes: its
    /// footnote and endnote marks, and its inline pictures on the baseline.
    /// The elements paint the pictures, in order.
    fn flow_objects(&self, paragraph: &Paragraph, colors: &PageColors) -> (Vec<FlowObject>, Vec<AnyElement>) {
        let zoom = self.zoom;
        let mut objects = Vec::new();
        let mut elements = Vec::new();
        // Marked text moves what follows it.
        let shift = |at: usize| match self.composition.as_ref().filter(|c| c.paragraph_id == paragraph.id) {
            Some(c) if at >= c.end => at + c.text.len() - (c.end - c.start),
            _ => at,
        };
        let runs = self.editor.shown_runs(paragraph);
        let mut at = 0;
        for run in runs {
            if let Some(mark) = run.display.note_mark.as_deref().filter(|m| !m.is_empty()) {
                let look = layout::run_look(run, paragraph);
                let size = px(look.size_points as f32 * PX_PER_POINT * zoom);
                let rise = px(look.rise_points as f32 * PX_PER_POINT * zoom);
                let factor = look.font_family.as_deref().and_then(layout::word_single_line);
                let flow = self.flow_run(mark.len(), Some(&look), false, false, colors, (size, rise, factor), paragraph.display.word_defaults);
                objects.push(FlowObject::Label { at: shift(at), text: mark.to_string().into(), run: Box::new(flow) });
            }
            at += run.text.len();
        }
        for (id, offset, w, h) in self.inline_pictures(&paragraph.id) {
            let (width, height) = (px(w as f32 * PX_PER_POINT * zoom), px(h as f32 * PX_PER_POINT * zoom));
            objects.push(FlowObject::Box { at: shift(offset), width, height });
            let picture = self.images.get(&id).cloned();
            elements.push(
                div()
                    .size_full()
                    .map(|d| match picture {
                        Some(image) => d.child(img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Contain)),
                        None => d.bg(colors.rule),
                    })
                    .into_any_element(),
            );
        }
        // Boxes keep their order among themselves, as the elements do.
        objects.sort_by_key(|o| match o {
            FlowObject::Box { at, .. } | FlowObject::Label { at, .. } => *at,
        });
        (objects, elements)
    }

    fn text_run(&self, len: usize, look: Option<&layout::RunLook>, marked: bool, selected: bool, colors: &PageColors) -> TextRun {
        // A highlight or run shading is the ground this run's color is judged on.
        let ground = look.and_then(|l| l.background.as_deref()).and_then(crate::colors::parse_hex);
        let shaded;
        let colors = match ground {
            Some(fill) => {
                shaded = colors.on(fill);
                &shaded
            }
            None => colors,
        };
        let color = match look.and_then(|l| l.color.as_deref()) {
            Some(hex) => match colors.authored(hex) {
                Some(RunColor::Rgb(c)) => rgb_hsla(c),
                _ => colors.text,
            },
            None if look.is_some_and(|l| l.link) => colors.link,
            None => colors.text,
        };
        // The font the file names, as this computer can paint it: the
        // document's own embedded copy or the installed font when there is
        // one, and only then Markie's metric-compatible stand-in (Carlito for
        // Calibri, and so on). The name in the file is never touched.
        let family: SharedString = look
            .and_then(|l| l.font_family.as_deref())
            .and_then(|name| markie_core::fonts::office_native_family(name, self.embedded_fonts.get(&name.trim().to_lowercase()).map(String::as_str)))
            .unwrap_or_else(|| DEFAULT_FONT.to_string())
            .into();
        let mut font = font(family);
        if look.is_some_and(|l| l.bold) {
            font.weight = FontWeight::BOLD;
        }
        if look.is_some_and(|l| l.italic) {
            font.style = FontStyle::Italic;
        }
        let underline = marked || look.is_some_and(|l| l.underline);
        let strike = look.filter(|l| l.strike || l.double_strike).map(|l| StrikethroughStyle { thickness: px(if l.double_strike { 2. } else { 1. }), color: Some(color) });
        TextRun {
            len,
            font,
            color,
            background_color: if selected { Some(colors.selection) } else { ground.map(rgb_hsla) },
            underline: underline.then_some(UnderlineStyle { thickness: px(1.), color: Some(color), wavy: false }),
            strikethrough: strike,
        }
    }

    /// One paragraph as styled text, with its list marker and change bar.
    /// `collapse` is the space the previous sibling already left below
    /// itself: CSS collapses adjacent vertical margins, so only the excess of
    /// this paragraph's space before is added.
    pub(crate) fn paragraph_element(&self, paragraph: &Paragraph, colors: &PageColors, collapse: Pixels) -> AnyElement {
        self.paragraph_with_break(paragraph, colors, collapse, BreakHint::default(), None)
    }

    /// A paragraph with Electron's page-break marker inside it: the marker
    /// is a block inside the run, so a break at the end of the text leaves
    /// the marker and then an empty line before the paragraph's space after,
    /// and a break that opens the text leaves an empty line above the marker.
    /// `drop` is the drop cap's paragraph when this paragraph draws it.
    fn paragraph_with_break(&self, paragraph: &Paragraph, colors: &PageColors, collapse: Pixels, hint: BreakHint, drop: Option<&Paragraph>) -> AnyElement {
        let zoom = self.zoom;
        let look = layout::paragraph_look(paragraph);
        // A shaded paragraph judges its text colors against its fill.
        let shaded;
        let colors = match look.shading.as_deref().and_then(crate::colors::parse_hex) {
            Some(fill) => {
                shaded = colors.on(fill);
                &shaded
            }
            None => colors,
        };
        let mut display = self.display_text(paragraph);
        let runs = self.text_runs(paragraph, &mut display, colors);
        // Electron's paragraph box is Georgia 12 pt; runs set their own size
        // and the box's line height is the strut every line keeps.
        let size = px(layout::DEFAULT_SIZE_POINTS as f32 * PX_PER_POINT * zoom);
        let multiple = look.line_multiple as f32;
        let line_height = size * multiple;
        let strut = TextRun { len: 1, font: font(DEFAULT_FONT), color: colors.text, background_color: None, underline: None, strikethrough: None };
        let rtl = paragraph.display.right_to_left;
        let align = if rtl { rtl_align(look.alignment) } else { flow_align(look.alignment) };
        let (objects, elements) = self.flow_objects(paragraph, colors);
        let mut flow = FlowText::new(display, runs, align, multiple, strut, size).first_line(px(look.first_line_px * zoom)).right_to_left(rtl).objects(objects, elements);
        if let Some(dp) = drop
            && let Some(cap) = dp.display.drop_cap
        {
            let mut letter = self.display_text(dp);
            let runs = self.text_runs(dp, &mut letter, colors);
            let gap = px(cap.gap_points as f32 * PX_PER_POINT * zoom);
            // The letter's own paragraph, drawn in its place: the caret,
            // selection and marked text in it show, and clicks find it.
            let tiny = TextRun { len: 1, font: font(DEFAULT_FONT), color: colors.text, background_color: None, underline: None, strikethrough: None };
            // One copy per copy of its paragraph, as Page view splits it.
            let copy = self.building.borrow().get(&dp.id).map_or(0, |p| p.copies.len());
            let text = FlowText::new(letter.clone(), runs.clone(), FlowAlign::Left, 1.0, tiny, px(1.)).keep(self.painted.borrow().get(&dp.id).and_then(|p| p.copies.get(copy)).map(|(layout, _)| layout));
            if !self.measuring.get() {
                let clip = self.clip.borrow().clone();
                self.building.borrow_mut().entry(dp.id.clone()).or_default().copies.push((text.layout().clone(), clip));
            }
            flow = flow.drop_cap(FlowDrop { text: letter.into(), runs, lines: cap.lines.max(1) as usize, gap, in_margin: cap.in_margin }).drop_text(text);
        }
        let mut size = size;
        let mut line_height = line_height;
        if look.word_lines {
            // Word has no strut of its own: an empty line is as tall as the paragraph mark's font.
            let mark = paragraph.runs.first().map(|r| layout::run_look(r, paragraph));
            size = px(layout::paragraph_size_points(paragraph) as f32 * PX_PER_POINT * zoom);
            let name = mark.as_ref().and_then(|m| m.font_family.clone());
            let family: SharedString = name
                .as_deref()
                .and_then(|n| markie_core::fonts::office_native_family(n, self.embedded_fonts.get(&n.trim().to_lowercase()).map(String::as_str)))
                .unwrap_or_else(|| DEFAULT_FONT.to_string())
                .into();
            let factor = name.as_deref().and_then(layout::word_single_line);
            let rule = match look.line {
                Some(LineRule::Exact(points)) => FlowLine::Exact(px(points as f32 * PX_PER_POINT * zoom)),
                Some(LineRule::AtLeast(points)) => FlowLine::AtLeast(px(points as f32 * PX_PER_POINT * zoom)),
                None => FlowLine::Word(multiple),
            };
            line_height = match rule {
                FlowLine::Exact(h) => h,
                _ => size * factor.unwrap_or(1.2) * multiple,
            };
            flow = flow.strut(TextRun { len: 1, font: font(family), color: colors.text, background_color: None, underline: None, strikethrough: None }, size).line(rule, factor);
            if look.default_tab_points > 0.0 {
                let scale = PX_PER_POINT * zoom;
                flow = flow.tabs(word_tab_stops(&look.tabs, scale), px(look.default_tab_points as f32 * scale), px(look.indent_px * zoom));
            }
            if !paragraph.display.bar_tabs.is_empty() {
                // Bar tabs are measured from the column's edge, as stops are.
                let scale = PX_PER_POINT * zoom;
                let xs = paragraph.display.bar_tabs.iter().map(|at| px(*at as f32 * scale - look.indent_px * zoom)).collect();
                flow = flow.bars(xs, px((0.5 * scale).max(1.0)), colors.text);
            }
        }
        // Last frame's lines, when the finished spec (tabs and line rule
        // included) is the same: each copy of a paragraph Page view splits
        // across pages takes over its own.
        let copy = self.building.borrow().get(&paragraph.id).map_or(0, |p| p.copies.len());
        let flow = flow.keep(self.painted.borrow().get(&paragraph.id).and_then(|p| p.copies.get(copy)).map(|(layout, _)| layout));
        if !self.measuring.get() {
            let clip = self.clip.borrow().clone();
            self.building.borrow_mut().entry(paragraph.id.clone()).or_default().copies.push((flow.layout().clone(), clip));
        }
        if let Some(probe) = self.probe.borrow().as_ref()
            && probe.paragraph.as_deref() == Some(paragraph.id.as_str())
        {
            probe.layout.borrow_mut().get_or_insert_with(|| flow.layout().clone());
        }
        // Word adds a paragraph's space before to the space after the one above; CSS collapses them.
        let before = px(look.before_points as f32 * PX_PER_POINT * zoom);
        let before = if look.word_lines { before } else { (before - collapse).max(px(0.)) };
        let after = px(look.after_points as f32 * PX_PER_POINT * zoom);
        let indent = px(look.indent_px * zoom);
        let right = px(look.indent_right_px * zoom);
        let marker = look.marker.clone().map(|text| self.marker_element(paragraph, &look, text, colors, line_height));
        // In a table Page view measures, each line, for where a row taller
        // than a page may break (view_page.rs).
        let lines = self.cell_lines.borrow().clone().map(|probe| page::line_probe(&probe, flow.layout().clone()));
        let text = div()
            .w_full()
            .relative()
            .when(!look.word_lines, |d| d.min_h(size * 1.4))
            .when_some(marker, |d, marker| d.child(div().absolute().top_0().left(px(look.marker_x_px * zoom)).child(marker)))
            .child(flow)
            .children(lines);
        let content = |d: Div| {
            d.when(hint.empty_line_before(), |d| d.child(div().h(line_height)).child(self.break_marker(colors)))
                .child(text)
                .when(hint.empty_line_after(), |d| d.child(self.break_marker(colors)).child(div().h(line_height)))
        };
        if look.borders.is_empty() && look.shading.is_none() {
            return content(div().w_full().relative().pt(before).pb(after).pl(indent).pr(right)).into_any_element();
        }
        word::bordered_paragraph(&look, colors, zoom, before, after, indent, right, content)
    }

    /// A list marker in the level's own look, else the paragraph's.
    fn marker_element(&self, paragraph: &Paragraph, look: &layout::ParagraphLook, text: String, colors: &PageColors, line_height: Pixels) -> AnyElement {
        let zoom = self.zoom;
        let first = paragraph.runs.first().map(|r| layout::run_look(r, paragraph));
        let points = look.marker_size_points.unwrap_or_else(|| layout::paragraph_size_points(paragraph));
        let size = px(points as f32 * PX_PER_POINT * zoom);
        let name = look.marker_font.clone().or_else(|| first.as_ref().and_then(|f| f.font_family.clone()));
        let family: SharedString = name
            .as_deref()
            .and_then(|name| markie_core::fonts::office_native_family(name, self.embedded_fonts.get(&name.trim().to_lowercase()).map(String::as_str)))
            .unwrap_or_else(|| DEFAULT_FONT.to_string())
            .into();
        let color = look
            .marker_color
            .as_deref()
            .or(first.as_ref().and_then(|f| f.color.as_deref()))
            .and_then(|hex| match colors.authored(hex) {
                Some(RunColor::Rgb(c)) => Some(rgb_hsla(c)),
                _ => None,
            })
            .unwrap_or(colors.text);
        let bold = look.marker_bold.or(first.as_ref().map(|f| f.bold)).unwrap_or(false);
        div()
            .text_size(size)
            .line_height(line_height.max(size * look.line_multiple as f32))
            .font_family(family)
            .when(bold, |d| d.font_weight(FontWeight::BOLD))
            .text_color(color)
            .whitespace_nowrap()
            .child(text)
            .into_any_element()
    }

    /// A picture that is not in a line (anchored, or in a file without
    /// line positions), above its paragraph's text at its own size. Word
    /// draws no frame and leaves no margin around it; a selected picture's
    /// outline is drawn over it, so it moves nothing (ENG-9524).
    fn picture_element(&self, id: &str, width_points: f64, height_points: f64, colors: &PageColors, cx: &mut Context<Self>) -> AnyElement {
        let zoom = self.zoom;
        let paragraph = self.editor.rich().images.iter().find(|i| i.id == id).map(|i| i.paragraph_id.clone()).unwrap_or_default();
        let selected = self.editor.focus.paragraph_id == paragraph;
        let picture = self.images.get(id).cloned();
        let button = div()
            .id(SharedString::from(format!("picture-{id}")))
            .flex_none()
            .max_w_full()
            .relative()
            .child(
                div()
                    .w(px(width_points as f32 * PX_PER_POINT * zoom))
                    .h(px(height_points as f32 * PX_PER_POINT * zoom))
                    .max_w_full()
                    .map(|d| match picture {
                        Some(image) => d.child(img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Contain)),
                        None => d.bg(colors.rule).child("Picture"),
                    }),
            )
            .when(selected, |d| d.child(div().absolute().top_0().left_0().size_full().border_1().border_color(colors.link)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.commit_composition();
                    this.editor.set_caret(TextPosition { paragraph_id: paragraph.clone(), offset: 0 }, false);
                    cx.stop_propagation();
                    this.changed(window, cx);
                }),
            );
        h_flex().w_full().child(button).into_any_element()
    }

    /// Electron's `::-webkit-scrollbar`: a 6 px gutter beside the page
    /// with an `--accent` thumb, rounded 3 px, `--muted` under the pointer.
    /// Dragging the thumb scrolls; a click on the track pages toward it.
    fn scrollbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (accent, hover) = (theme.accent, theme.muted_foreground);
        let scroll = self.scroll.clone();
        let drag = self.thumb_drag.clone();
        let hovered = self.thumb_hover.clone();
        div()
            .id("word-scrollbar")
            .flex_none()
            .w(px(layout::SCROLLBAR_PX))
            .h_full()
            .bg(theme.secondary)
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let view = scroll.bounds().size.height.into();
                        let content = view + f32::from(scroll.max_offset().y);
                        let track: f32 = bounds.size.height.into();
                        let Some((top, len)) = layout::scrollbar_thumb(view, content, -f32::from(scroll.offset().y), track) else { return };
                        let thumb = Bounds::new(point(bounds.origin.x, bounds.origin.y + px(top)), size(bounds.size.width, px(len)));
                        let lit = drag.get().is_some() || thumb.contains(&window.mouse_position());
                        hovered.set(lit);
                        window.paint_quad(fill(thumb, if lit { hover } else { accent }).corner_radii(px(3.)));
                        let (scroll_down, drag_down) = (scroll.clone(), drag.clone());
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                            if !phase.bubble() || event.button != MouseButton::Left || !bounds.contains(&event.position) {
                                return;
                            }
                            if thumb.contains(&event.position) {
                                drag_down.set(Some(f32::from(event.position.y - thumb.origin.y)));
                            } else {
                                let mut offset = scroll_down.offset();
                                let page = px(view);
                                offset.y = if event.position.y < thumb.origin.y { offset.y + page } else { offset.y - page };
                                offset.y = offset.y.min(px(0.)).max(-scroll_down.max_offset().y);
                                scroll_down.set_offset(offset);
                            }
                            window.refresh();
                            cx.stop_propagation();
                        });
                        let (scroll_move, drag_move, hover_move) = (scroll.clone(), drag.clone(), hovered.clone());
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                            if !phase.bubble() {
                                return;
                            }
                            if let Some(grab) = drag_move.get() {
                                if event.pressed_button != Some(MouseButton::Left) {
                                    drag_move.set(None);
                                } else {
                                    let top = f32::from(event.position.y - bounds.origin.y) - grab;
                                    let mut offset = scroll_move.offset();
                                    offset.y = -px(layout::scrollbar_offset(view, content, top, track));
                                    scroll_move.set_offset(offset);
                                }
                                window.refresh();
                            } else if thumb.contains(&event.position) != hover_move.get() {
                                window.refresh();
                            }
                        });
                        let drag_up = drag.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, _, window, _| {
                            if drag_up.take().is_some() {
                                window.refresh();
                            }
                        });
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    /// A paragraph's width on one unwrapped line, list indent included: the
    /// max-content width a table cell gives it.
    fn max_content_px(&self, paragraph: &Paragraph, colors: &PageColors, window: &Window) -> f32 {
        let mut display = self.display_text(paragraph);
        let indent = layout::paragraph_look(paragraph).indent_px * self.zoom;
        let mut at = 0;
        let mut widest = 0f32;
        let mut line = 0f32;
        for run in self.text_runs(paragraph, &mut display, colors) {
            let end = (at + run.run.len).min(display.len());
            let text = &display[at..end];
            for (i, piece) in text.split('\n').enumerate() {
                if i > 0 {
                    widest = widest.max(line);
                    line = 0.;
                }
                if !piece.is_empty() {
                    let shaped = window.text_system().shape_line(piece.to_string().into(), run.size, &[TextRun { len: piece.len(), ..run.run.clone() }], None);
                    line += f32::from(shaped.width);
                }
            }
            at = end;
        }
        widest.max(line) + indent
    }

    /// The space a paragraph leaves below itself, for margin collapsing.
    /// A paragraph that shares its box with the next keeps that space inside the box.
    fn after_px(&self, paragraph: &Paragraph) -> Pixels {
        if paragraph.display.joins_next {
            return px(0.);
        }
        px(layout::paragraph_look(paragraph).after_points as f32 * PX_PER_POINT * self.zoom)
    }

    /// Electron's `.docs-page-break-marker`: a dashed rule labelled "Page break".
    fn break_marker(&self, colors: &PageColors) -> AnyElement {
        div()
            .w_full()
            .h(px(20. * self.zoom))
            .my(px(10. * self.zoom))
            .border_t_1()
            .border_dashed()
            .border_color(colors.muted)
            // 9 px Geist at its normal line height, scaled with the page.
            .text_size(px(9. * self.zoom))
            .line_height(px(10. * self.zoom))
            .text_center()
            .text_color(colors.muted)
            .child("Page break")
            .into_any_element()
    }

    /// The pictures drawn above a paragraph's text: DOCX pictures anchored
    /// to it that are not in its lines, in order.
    fn pictures_of(&self, id: &str) -> Vec<(String, f64, f64)> {
        let doc = self.editor.rich();
        self.sheet
            .pictures
            .get(id)
            .map(|list| list.iter().filter_map(|&i| doc.images.get(i)).filter(|i| i.inline_offset.is_none()).map(|i| (i.id.clone(), i.width_points, i.height_points)).collect())
            .unwrap_or_default()
    }

    /// The pictures in a paragraph's lines, by the byte they sit before.
    fn inline_pictures(&self, id: &str) -> Vec<(String, usize, f64, f64)> {
        let doc = self.editor.rich();
        let mut list: Vec<(String, usize, f64, f64)> = self
            .sheet
            .pictures
            .get(id)
            .map(|list| list.iter().filter_map(|&i| doc.images.get(i)).filter_map(|i| i.inline_offset.map(|at| (i.id.clone(), at, i.width_points, i.height_points))).collect())
            .unwrap_or_default();
        list.sort_by_key(|p| p.1);
        list
    }

    /// A paragraph shows its text unless it holds only pictures drawn above it.
    fn shows_text(&self, paragraph: &Paragraph) -> bool {
        let doc = self.editor.rich();
        let pictures = self.sheet.pictures.get(&paragraph.id).map(Vec::as_slice).unwrap_or_default();
        let above = pictures.iter().filter_map(|&i| doc.images.get(i)).any(|i| i.inline_offset.is_none());
        let inline = pictures.iter().filter_map(|&i| doc.images.get(i)).any(|i| i.inline_offset.is_some());
        !above || inline || !paragraph.text.is_empty() || !paragraph.runs.iter().all(|r| r.page_breaks.is_empty())
    }

    /// Word's footnote separator: a short rule a line below the text.
    fn note_rule(&self, colors: &PageColors) -> AnyElement {
        let scale = PX_PER_POINT * self.zoom;
        div()
            .w_full()
            .pt(px(12. * scale))
            .h(px(24. * scale))
            .flex()
            .items_center()
            .child(div().w(px(144. * scale)).h(px((0.5 * scale).max(1.0))).bg(colors.text))
            .into_any_element()
    }

    /// The space a block leaves below itself, as `block_element` returns it,
    /// without building it. `collapse` is what the block above left.
    fn block_after(&self, block: &Block, collapse: Pixels) -> Pixels {
        match block {
            Block::Paragraph(id) => match self.editor.paragraph(id) {
                None => collapse,
                // A drop cap's paragraph is drawn by the next.
                Some(_) if self.sheet.dropped.contains(id) => collapse,
                Some(paragraph) if self.shows_text(paragraph) => self.after_px(paragraph),
                Some(_) => px(0.),
            },
            Block::Table(id) => {
                if self.editor.rich().tables.iter().any(|t| &t.id == id) {
                    px(0.)
                } else {
                    collapse
                }
            }
        }
    }

    /// A block: a paragraph with its pictures and break marker, or a table.
    /// Returns the element and the space it leaves below itself.
    fn block_element(&self, block: &Block, hint: BreakHint, collapse: Pixels, colors: &PageColors, window: &Window, cx: &mut Context<Self>) -> (AnyElement, Pixels) {
        let zoom = self.zoom;
        let doc = self.editor.rich();
        match block {
            Block::Paragraph(id) => {
                let Some(paragraph) = self.editor.paragraph(id) else { return (div().into_any_element(), collapse) };
                if self.sheet.dropped.contains(id) {
                    return (div().into_any_element(), collapse);
                }
                let pictures = self.pictures_of(id);
                let show_text = self.shows_text(paragraph);
                let elements: Vec<AnyElement> = pictures.iter().map(|(pid, w, h)| self.picture_element(pid, *w, *h, colors, cx)).collect();
                // Pictures leave no margin: the text's space before collapses with what the block above left.
                let collapse = if pictures.is_empty() { collapse } else { px(0.) };
                let drop = self.sheet.drops.get(id).and_then(|d| self.editor.paragraph(d));
                let element = v_flex()
                    .w_full()
                    .when(self.sheet.rules.contains(id), |d| d.child(self.note_rule(colors)))
                    .children(elements)
                    .when(show_text, |d| d.child(self.paragraph_with_break(paragraph, colors, collapse, hint, drop)))
                    .when(!show_text && (hint.before || hint.after), |d| d.child(self.break_marker(colors)))
                    .into_any_element();
                let after = if show_text { self.after_px(paragraph) } else { px(0.) };
                (element, after)
            }
            Block::Table(id) => {
                let Some(table) = doc.tables.iter().find(|t| &t.id == id) else { return (div().into_any_element(), collapse) };
                // Word tables draw at their own grid widths, borders and shading.
                if table.display.grid_points.iter().sum::<f64>() > 0.0 {
                    return (self.word_table(table, colors), px(0.));
                }
                let cell_pad = px(layout::CELL_PADDING_PX * zoom);
                let columns = table.rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
                let mut content = vec![0f32; columns];
                for row in &table.rows {
                    for (column, cell) in row.cells.iter().enumerate() {
                        for p in cell.paragraph_ids.iter().filter_map(|pid| self.editor.paragraph(pid)) {
                            content[column] = content[column].max(self.max_content_px(p, colors, window));
                        }
                    }
                }
                let fractions = layout::column_fractions(&content, zoom);
                let probe = self.take_row_probe();
                // A slice of a long table on one page draws only its rows,
                // below the table's 1 px top border (view_page.rs).
                let shown = self.rows_window.borrow_mut().take();
                let element = v_flex()
                    .w_full()
                    .border_l_1()
                    .border_t_1()
                    .border_color(colors.rule)
                    .children(shown.as_ref().filter(|w| w.above > 1.0).map(|w| div().flex_none().h(px(w.above - 1.0))))
                    .children(table.rows.iter().enumerate().filter(|(r, _)| shown.as_ref().is_none_or(|w| w.rows.contains(r))).map(|(_, row)| {
                        let last = row.cells.len().saturating_sub(1);
                        h_flex().w_full().items_stretch().relative().children(probe.as_ref().map(page::row_probe)).children(row.cells.iter().enumerate().map(|(column, cell)| {
                            let mut previous = px(0.);
                            v_flex()
                                .map(|d| if column == last { d.flex_1() } else { d.flex_none().w(relative(fractions.get(column).copied().unwrap_or(0.))) })
                                .min_w(px(layout::CELL_MIN_PX * zoom))
                                .border_r_1()
                                .border_b_1()
                                .border_color(colors.rule)
                                .p(cell_pad)
                                .children(cell.paragraph_ids.iter().filter_map(|pid| self.editor.paragraph(pid)).map(|p| {
                                    let element = self.paragraph_element(p, colors, previous);
                                    previous = self.after_px(p);
                                    element
                                }))
                        }))
                    }))
                    .into_any_element();
                (element, px(0.))
            }
        }
    }

    /// Decode the document's pictures, once per structural version of the document.
    fn refresh_images(&mut self) {
        let doc = self.editor.doc();
        let key = (self.editor.structure_generation(), doc.images.as_ptr() as usize);
        if self.images_key == Some(key) {
            return;
        }
        self.images_key = Some(key);
        self.images.retain(|id, _| doc.images.iter().any(|i| &i.id == id));
        for picture in &doc.images {
            if self.images.contains_key(&picture.id) {
                continue;
            }
            if let Ok(bytes) = rich_image_bytes(doc, &picture.id) {
                let format = match picture.content_type {
                    ImageType::Png => ImageFormat::Png,
                    ImageType::Jpeg => ImageFormat::Jpeg,
                };
                self.images.insert(picture.id.clone(), Arc::new(Image::from_bytes(format, bytes)));
            }
        }
    }

    /// The document on one sheet, as Electron draws it: the paper size,
    /// margins and shadow in Page view, a 960 px column in Continuous view.
    /// Explicit page breaks show as markers; the sheet is never split.
    ///
    /// Only the blocks `plan_sheet` picks are built; the rest are spacers of
    /// their measured height (sheet.rs). Each drawn block reports its height
    /// for the next frame.
    fn render_sheet(&mut self, colors: &PageColors, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.mode == ViewMode::Page {
            return self.render_pages(colors, window, cx);
        }
        self.reveal_cover.set(None);
        let plan = self.plan_sheet(window);
        #[cfg(test)]
        {
            self.most_drawn = self.most_drawn.max(plan.iter().filter(|p| matches!(p, Piece::Draw(_))).count());
        }
        let doc = self.editor.rich();
        let zoom = self.zoom;
        let scale = PX_PER_POINT * zoom;
        let theme = cx.theme().clone();
        let mut blocks: Vec<AnyElement> = Vec::with_capacity(plan.len());
        let mut floating: Vec<AnyElement> = Vec::new();
        for piece in plan {
            let (i, top) = match piece {
                Piece::Space(height) => {
                    blocks.push(div().w_full().h(px(height)).into_any_element());
                    continue;
                }
                Piece::Draw(i) => (i, None),
                Piece::Float(i, top) => (i, Some(top)),
            };
            let Some(block) = self.sheet.blocks.get(i).cloned() else { continue };
            let hint = self.sheet.hints.get(i).copied().unwrap_or_default();
            let collapse = self.sheet.collapse.get(i).copied().unwrap_or(px(0.));
            self.measuring.set(top.is_some());
            let (element, _) = self.block_element(&block, hint, collapse, colors, window, cx);
            self.measuring.set(false);
            let measured = self.measured.clone();
            let laid_at = self.sheet.width;
            let cover = (self.sheet.cover == Some(i)).then(|| self.reveal_cover.clone());
            let report = canvas(
                move |bounds, window, _| {
                    let width = f32::from(bounds.size.width);
                    measured.borrow_mut().blocks.push((i, width, f32::from(bounds.size.height), None, None, None));
                    if let Some(cover) = &cover {
                        cover.set(Some(f32::from(bounds.top())));
                    }
                    // The sheet changed width under its blocks, by a change this
                    // frame did not plan for: the next frame lays it out again.
                    if laid_at.is_some_and(|w| (w - width).abs() > 0.01) {
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            );
            let block = div().relative().w_full().child(element).child(report.absolute().top_0().left_0().size_full());
            match top {
                None => {
                    // The room floating objects keep above the block, outside its measured height.
                    if let Some(room) = self.float_room(i) {
                        blocks.push(div().w_full().flex_none().h(px(room)).into_any_element());
                    }
                    blocks.push(block.into_any_element())
                }
                // Over the space it counts as, moving nothing and painting nothing.
                Some(top) => floating.push(div().absolute().left_0().top(px(top)).w_full().invisible().child(block).into_any_element()),
            }
        }
        let (behind, front, reach) = self.float_layers(colors, window, cx);
        let content = v_flex().w_full().relative().min_h(px(reach)).children(behind).children(blocks).children(floating).children(front);
        let l = doc.page_layout;
        match self.mode {
            ViewMode::Page => div()
                .flex_none()
                .mx_auto()
                .bg(colors.paper)
                .border_1()
                .border_color(theme.border)
                .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.133), offset: point(px(0.), px(1.)), blur_radius: px(7.), spread_radius: px(0.), inset: false }])
                .w(px(l.width_points as f32 * scale))
                .min_h(px(l.height_points as f32 * scale))
                .pt(px(l.margin_top_points as f32 * scale))
                .pr(px(l.margin_right_points as f32 * scale))
                .pb(px(l.margin_bottom_points as f32 * scale))
                .pl(px(l.margin_left_points as f32 * scale))
                .child(content)
                .into_any_element(),
            ViewMode::Continuous => {
                div().w_full().max_w(px(960. * zoom)).flex_1().mx_auto().bg(colors.paper).p(px(32. * zoom)).child(content).into_any_element()
            }
        }
    }

    /// Where the sheet's content starts below the top of the scrolled area:
    /// the surface's 30 px padding, then the page's border and top margin or
    /// the continuous column's padding.
    fn content_top(&self) -> f32 {
        match self.mode {
            // The pages' surface: Page view places by `PageState::tops` (view_page.rs).
            ViewMode::Page => page::SURFACE_PAD,
            ViewMode::Continuous => 30. + 32. * self.zoom,
        }
    }

    /// The room the continuous column will have in a frame laid out beside
    /// `new` (the window's width, the outline, the tool panel, the
    /// scrollbar): the surface as last frame laid it out beside `old`, less
    /// its 30 px padding either side, give or take what changed beside it.
    /// The column is 960 px at most; while there is room for that, its width
    /// does not change.
    fn room(&self, old: Option<Frame>, new: Frame) -> f32 {
        let beside = |(width, outline, tool, scrollbar): Frame| {
            f32::from_bits(width)
                - if outline { OUTLINE_WIDTH } else { 0.0 }
                - if tool { crate::tools::TOOL_WIDTH } else { 0.0 }
                - if scrollbar { layout::SCROLLBAR_PX } else { 0.0 }
        };
        f32::from(self.scroll.bounds().size.width) + old.map_or(0.0, |old| beside(new) - beside(old)) - 60.0
    }

    /// What a block counts as before it is first drawn: its lines at about
    /// half an em a character, its spacing, pictures and page-break marker.
    fn guess_height(&self, block: &Block, hint: BreakHint, collapse: Pixels, width: f32) -> f32 {
        let zoom = self.zoom;
        let line_of = |p: &Paragraph| {
            let size = layout::paragraph_size_points(p) as f32 * PX_PER_POINT * zoom;
            let look = layout::paragraph_look(p);
            (size, size * look.line_multiple as f32, look)
        };
        let paragraph_height = |p: &Paragraph, room: f32, collapse: f32| {
            let (size, line, look) = line_of(p);
            let per_line = ((room - look.indent_px * zoom) / (size * 0.5)).max(1.0);
            let lines = (p.text.chars().count() as f32 / per_line).ceil().max(1.0);
            let before = (look.before_points as f32 * PX_PER_POINT * zoom - collapse).max(0.0);
            before + lines * line.max(size * 1.4) + look.after_points as f32 * PX_PER_POINT * zoom
        };
        match block {
            Block::Paragraph(id) => {
                let Some(p) = self.editor.paragraph(id) else { return 0.0 };
                if self.sheet.dropped.contains(id) {
                    return 0.0;
                }
                let pictures: f32 = self.pictures_of(id).iter().map(|(_, _, h)| *h as f32 * PX_PER_POINT * zoom).sum();
                let (_, line, _) = line_of(p);
                // A picture in a line makes the line as tall as it.
                let inline: f32 = self.inline_pictures(id).iter().map(|(_, _, _, h)| (*h as f32 * PX_PER_POINT * zoom - line).max(0.0)).sum();
                let text = if self.shows_text(p) { paragraph_height(p, width, f32::from(collapse)) + inline } else { 0.0 };
                text + pictures + hint.added_px(line / zoom) * zoom
            }
            Block::Table(id) => {
                let Some(table) = self.editor.rich().tables.iter().find(|t| &t.id == id) else { return 0.0 };
                let columns = table.rows.iter().map(|r| r.cells.len()).max().unwrap_or(1).max(1) as f32;
                let pad = 2.0 * layout::CELL_PADDING_PX * zoom + 1.0;
                table
                    .rows
                    .iter()
                    .map(|row| {
                        row.cells
                            .iter()
                            .map(|c| c.paragraph_ids.iter().filter_map(|pid| self.editor.paragraph(pid)).map(|p| paragraph_height(p, width / columns - pad, 0.0)).sum::<f32>())
                            .fold(0.0, f32::max)
                            + pad
                    })
                    .sum::<f32>()
                    + 1.0
            }
        }
    }

    /// Read the blocks again after the document, the zoom or the mode
    /// changed: what each block is, what its height depends on, and its
    /// height when that is unchanged.
    fn rebuild_sheet(&mut self, doc_key: DocKey, look_key: LookKey, window: &Window) {
        let look_changed = self.sheet.look != Some(look_key);
        let old_zoom = self.sheet.look.map(|(z, _, _)| f32::from_bits(z));
        let same_mode = self.sheet.look.is_some_and(|(_, m, _)| m == look_key.1);
        let old: HashMap<String, Slot> = std::mem::take(&mut self.sheet.slots).into_iter().map(|s| (s.id.clone(), s)).collect();
        self.sheet.doc = Some(doc_key);
        self.sheet.look = Some(look_key);
        if look_changed {
            self.sheet.width = None;
        }
        let scale = window.scale_factor();
        let doc: &RichDocument = self.editor.rich();
        let mut pictures: HashMap<String, Vec<usize>> = HashMap::new();
        if doc.format == Format::Docx {
            // A floating picture draws with its object (view_float.rs), not in its paragraph.
            let floating: std::collections::HashSet<&str> = doc.floats.iter().flat_map(|f| &f.shapes).filter_map(|s| s.picture_id.as_deref()).collect();
            for (i, picture) in doc.images.iter().enumerate().filter(|(_, p)| !floating.contains(p.id.as_str())) {
                pictures.entry(picture.paragraph_id.clone()).or_default().push(i);
            }
        }
        self.sheet.pictures = pictures;
        let editor = &self.editor;
        let by_paragraph = layout::break_hints(doc, |id| editor.paragraph(id).map_or(0, |p| p.text.len()));
        let paged = self.mode == ViewMode::Page;
        let width = self.sheet.width.unwrap_or_else(|| match self.mode {
            ViewMode::Page => {
                let l = doc.page_layout;
                (l.width_points - l.margin_left_points - l.margin_right_points) as f32 * PX_PER_POINT * self.zoom
            }
            ViewMode::Continuous => (f32::from(window.viewport_size().width) - 60.0).min(960.0 * self.zoom) - 64.0 * self.zoom,
        });
        // The sheet's blocks: the body, then the notes' paragraphs, each kind under its separator.
        // Page view sets a footnote with a mark in the body at its page's foot, under the page's own separator.
        let mut blocks = doc.blocks.clone();
        let mut rules = HashSet::new();
        let mut footnotes = Vec::new();
        for kind in [NoteKind::Footnote, NoteKind::Endnote] {
            let mut first = true;
            for note in doc.notes.iter().filter(|n| n.kind == kind) {
                let start = blocks.len();
                let foot = paged && kind == NoteKind::Footnote && !note.paragraph_ids.is_empty();
                let reference = note.reference.as_ref().filter(|_| foot);
                for pid in &note.paragraph_ids {
                    if first && reference.is_none() {
                        rules.insert(pid.clone());
                        first = false;
                    }
                    blocks.push(Block::Paragraph(pid.clone()));
                }
                if let Some(r) = reference {
                    footnotes.push(page::FootRef { paragraph: r.paragraph_id.clone(), offset: r.offset, blocks: start..blocks.len() });
                }
            }
        }
        // A drop cap's paragraph is drawn by the paragraph after it.
        let mut drops = HashMap::new();
        let mut dropped = HashSet::new();
        for pair in blocks.windows(2) {
            if let [Block::Paragraph(cap), Block::Paragraph(next)] = pair
                && !dropped.contains(cap)
                && self.editor.paragraph(cap).is_some_and(|p| p.display.drop_cap.is_some() && !p.text.trim().is_empty())
                && self.editor.paragraph(next).is_some_and(|p| p.display.drop_cap.is_none())
            {
                drops.insert(next.clone(), cap.clone());
                dropped.insert(cap.clone());
            }
        }
        self.sheet.rules = rules;
        self.sheet.footnotes = footnotes;
        self.sheet.drops = drops;
        self.sheet.dropped = dropped;
        let mut block_of = HashMap::new();
        let mut hints = Vec::with_capacity(blocks.len());
        let mut collapses = Vec::with_capacity(blocks.len());
        let mut slots = Vec::with_capacity(blocks.len());
        let mut collapse = px(0.);
        for (i, block) in blocks.iter().enumerate() {
            let (id, hint) = match block {
                Block::Paragraph(id) => (id, by_paragraph.get(id).copied().unwrap_or_default()),
                Block::Table(id) => (id, BreakHint::default()),
            };
            let stamp = self.block_stamp(i, block, hint, collapse, Some(&mut block_of));
            let mut cuts = None;
            let mut marks = None;
            let mut splits = None;
            let (guess, estimated) = match old.get(id.as_str()) {
                Some(slot) if !look_changed && slot.stamp == stamp => {
                    slots.push(slot.clone());
                    hints.push(hint);
                    collapses.push(collapse);
                    collapse = self.block_after(block, collapse);
                    continue;
                }
                // Its content changed: it is drawn at once, as tall as it was until then.
                Some(slot) if !look_changed => (slot.size(), slot.estimated && slot.height.is_none()),
                // The old height at the new zoom is a close guess in the same mode.
                Some(slot) if same_mode && slot.height.is_some() => {
                    let ratio = old_zoom.map_or(1.0, |z| self.zoom / z);
                    cuts = slot.cuts.as_ref().map(|c| c.iter().map(|y| y * ratio).collect::<Vec<f32>>().into());
                    marks = slot.marks.as_ref().map(|m| m.iter().map(|&(at, y)| (at, y * ratio)).collect::<Vec<_>>().into());
                    splits = slot.splits.as_ref().map(|s| s.iter().map(|y| y * ratio).collect::<Vec<f32>>().into());
                    (slot.size() * ratio, true)
                }
                // Page view: no break markers, at the block's own column's width.
                _ if paged => (self.guess_height(block, BreakHint::default(), collapse, self.page_block_width(i)), true),
                _ => (self.guess_height(block, hint, collapse, width), true),
            };
            // On the device-pixel grid, as every laid-out height is: the scroll
            // then moves by whole device pixels as estimates become heights,
            // and what is on screen keeps its exact pixels.
            let guess = (guess * scale).round() / scale;
            let meta = paged.then(|| Rc::new(self.block_meta(block, hint, f32::from(collapse))));
            slots.push(Slot { id: id.clone(), stamp, height: None, guess, estimated, cuts, meta, marks, splits });
            hints.push(hint);
            collapses.push(collapse);
            collapse = self.block_after(block, collapse);
        }
        self.sheet.slots = slots;
        self.sheet.hints = hints;
        self.sheet.collapse = collapses;
        // The marks each paragraph block measures for its footnotes.
        let mut marks: HashMap<usize, Vec<usize>> = HashMap::new();
        for f in &self.sheet.footnotes {
            if let Some(&b) = block_of.get(&f.paragraph)
                && matches!(blocks.get(b), Some(Block::Paragraph(id)) if *id == f.paragraph)
            {
                marks.entry(b).or_default().push(f.offset);
            }
        }
        self.sheet.marks = marks;
        self.sheet.block_of = block_of;
        self.sheet.blocks = blocks;
        self.sheet.last_structure = Some(self.editor.structure_generation());
        self.sheet.last_text_seq = self.editor.text_seq();
    }

    /// Update only the blocks touched by recent in-place run-text edits and
    /// structural paragraph splices. Returns `false` when a full `rebuild_sheet`
    /// is needed.
    fn try_update_sheet_blocks(&mut self, doc_key: DocKey, window: &Window) -> bool {
        if self.sheet.doc.is_none_or(|d| d.2 != doc_key.2)
            || self.sheet.last_structure != Some(self.editor.structure_generation())
            || !self.sheet.footnotes.is_empty()
        {
            return false;
        }
        let Some(edits) = self.editor.incremental_edits_since(self.sheet.last_text_seq) else {
            return false;
        };
        if edits.is_empty() {
            self.sheet.doc = Some(doc_key);
            return true;
        }

        let has_splice = edits.iter().any(|e| matches!(e, IncrementalEdit::ParagraphSplice { .. }));
        if has_splice {
            let doc = self.editor.rich();
            if !self.sheet.drops.is_empty()
                || !self.sheet.dropped.is_empty()
                || !self.sheet.rules.is_empty()
                || !doc.notes.is_empty()
            {
                return false;
            }
            for edit in &edits {
                let IncrementalEdit::ParagraphSplice {
                    old_count,
                    new_count,
                    body_block_first,
                    table_id,
                    removed_ids,
                    inserted_ids,
                    ..
                } = edit
                else {
                    continue;
                };
                if removed_ids.len() != *old_count || inserted_ids.len() != *new_count {
                    return false;
                }
                if body_block_first.is_none() && table_id.is_none() {
                    return false;
                }
                for id in removed_ids.iter().chain(inserted_ids.iter()) {
                    if self.sheet.pictures.contains_key(id) {
                        return false;
                    }
                    if let Some(p) = self.editor.paragraph(id)
                        && (p.display.drop_cap.is_some() || p.runs.iter().any(|r| !r.page_breaks.is_empty()))
                    {
                        return false;
                    }
                }
            }
        }

        let mut removed_slots: HashMap<String, Slot> = HashMap::new();
        let mut dirty_para_ids: HashSet<String> = HashSet::new();
        let mut dirty_table_ids: HashSet<String> = HashSet::new();
        let mut placeholder_ids: HashSet<String> = HashSet::new();

        for edit in edits {
            match edit {
                IncrementalEdit::Text(para_ids) => {
                    dirty_para_ids.extend(para_ids);
                }
                IncrementalEdit::ParagraphSplice {
                    old_count,
                    new_count,
                    body_block_first,
                    table_id,
                    removed_ids,
                    inserted_ids,
                    changed_neighbor_ids,
                    ..
                } => {
                    if let Some(b0) = body_block_first {
                        if b0 + old_count > self.sheet.blocks.len() {
                            return false;
                        }
                        for (k, rid) in removed_ids.iter().enumerate() {
                            if !matches!(&self.sheet.blocks[b0 + k], Block::Paragraph(id) if id == rid)
                                || self.sheet.hints[b0 + k] != BreakHint::default()
                            {
                                return false;
                            }
                        }
                        let placeholders = inserted_ids.iter().map(|id| Slot {
                            id: id.clone(),
                            stamp: 0,
                            height: None,
                            guess: 0.0,
                            estimated: true,
                            cuts: None,
                            meta: None,
                            marks: None,
                            splits: None,
                        });
                        for old_slot in self.sheet.slots.splice(b0..b0 + old_count, placeholders) {
                            if !placeholder_ids.remove(&old_slot.id) {
                                removed_slots.insert(old_slot.id.clone(), old_slot);
                            }
                        }
                        self.sheet.blocks.splice(
                            b0..b0 + old_count,
                            inserted_ids.iter().map(|id| Block::Paragraph(id.clone())),
                        );
                        self.sheet.hints.splice(b0..b0 + old_count, std::iter::repeat_n(BreakHint::default(), new_count));
                        self.sheet.collapse.splice(b0..b0 + old_count, std::iter::repeat_n(px(0.), new_count));

                        for rid in &removed_ids {
                            self.sheet.block_of.remove(rid);
                            dirty_para_ids.remove(rid);
                        }
                        let delta = new_count as isize - old_count as isize;
                        if delta != 0 {
                            let shift_from = b0 + old_count;
                            for b in self.sheet.block_of.values_mut() {
                                if *b >= shift_from {
                                    *b = (*b as isize + delta) as usize;
                                }
                            }
                        }
                        for (k, id) in inserted_ids.iter().enumerate() {
                            self.sheet.block_of.insert(id.clone(), b0 + k);
                            dirty_para_ids.insert(id.clone());
                            placeholder_ids.insert(id.clone());
                        }
                        dirty_para_ids.extend(changed_neighbor_ids);
                    } else if let Some(tid) = table_id {
                        let table_block_idx = removed_ids
                            .iter()
                            .find_map(|rid| self.sheet.block_of.get(rid).copied())
                            .or_else(|| self.sheet.blocks.iter().position(|b| matches!(b, Block::Table(id) if id == &tid)));
                        let Some(table_block_idx) = table_block_idx else { return false };
                        for rid in &removed_ids {
                            self.sheet.block_of.remove(rid);
                            dirty_para_ids.remove(rid);
                        }
                        for id in &inserted_ids {
                            self.sheet.block_of.insert(id.clone(), table_block_idx);
                        }
                        dirty_table_ids.insert(tid);
                        dirty_para_ids.extend(changed_neighbor_ids);
                    }
                }
            }
        }

        if has_splice && self.sheet.blocks.len() != self.editor.rich().blocks.len() {
            return false;
        }

        let mut blocks_to_update: Vec<usize> = Vec::with_capacity(dirty_para_ids.len() + dirty_table_ids.len());
        for pid in &dirty_para_ids {
            let Some(p) = self.editor.paragraph(pid) else { return false };
            if p.display.drop_cap.is_some()
                || self.sheet.drops.contains_key(pid)
                || self.sheet.dropped.contains(pid)
                || self.sheet.pictures.contains_key(pid)
                || p.runs.iter().any(|r| !r.page_breaks.is_empty())
            {
                return false;
            }
            let Some(&block_idx) = self.sheet.block_of.get(pid) else {
                return false;
            };
            blocks_to_update.push(block_idx);
        }
        for tid in &dirty_table_ids {
            let table_block_idx = self
                .editor
                .rich()
                .tables
                .iter()
                .find(|t| &t.id == tid)
                .and_then(|t| t.rows.first()?.cells.first()?.paragraph_ids.first())
                .and_then(|pid| self.sheet.block_of.get(pid).copied())
                .or_else(|| self.sheet.blocks.iter().position(|b| matches!(b, Block::Table(id) if id == tid)));
            let Some(block_idx) = table_block_idx else { return false };
            blocks_to_update.push(block_idx);
        }
        blocks_to_update.sort_unstable();
        blocks_to_update.dedup();

        // Refresh margin-collapse values across touched blocks and propagate
        // to any following block whose incoming collapse changed.
        if has_splice {
            let mut extra_blocks: Vec<usize> = Vec::new();
            for &b in &blocks_to_update {
                let prev = if b == 0 {
                    px(0.)
                } else {
                    self.block_after(&self.sheet.blocks[b - 1], self.sheet.collapse[b - 1])
                };
                self.sheet.collapse[b] = prev;
                let mut cur = self.block_after(&self.sheet.blocks[b], prev);
                let mut k = b + 1;
                while k < self.sheet.blocks.len() && self.sheet.collapse[k] != cur {
                    self.sheet.collapse[k] = cur;
                    extra_blocks.push(k);
                    cur = self.block_after(&self.sheet.blocks[k], cur);
                    k += 1;
                }
            }
            if !extra_blocks.is_empty() {
                blocks_to_update.extend(extra_blocks);
                blocks_to_update.sort_unstable();
                blocks_to_update.dedup();
            }
        }

        let scale = window.scale_factor();
        let paged = self.mode == ViewMode::Page;
        let width = self.sheet.width.unwrap_or_else(|| match self.mode {
            ViewMode::Page => {
                let l = self.editor.rich().page_layout;
                (l.width_points - l.margin_left_points - l.margin_right_points) as f32 * PX_PER_POINT * self.zoom
            }
            ViewMode::Continuous => (f32::from(window.viewport_size().width) - 60.0).min(960.0 * self.zoom) - 64.0 * self.zoom,
        });

        for block_idx in blocks_to_update {
            let Some(block) = self.sheet.blocks.get(block_idx) else { return false };
            let hint = self.sheet.hints[block_idx];
            let collapse = self.sheet.collapse[block_idx];
            let stamp = self.block_stamp(block_idx, block, hint, collapse, None);
            let id = match block {
                Block::Paragraph(id) | Block::Table(id) => id.clone(),
            };
            let is_placeholder = placeholder_ids.remove(&id);
            let prior = if is_placeholder {
                removed_slots.remove(&id)
            } else {
                Some(self.sheet.slots[block_idx].clone())
            };
            match prior {
                Some(old_slot) if old_slot.stamp == stamp => {
                    if is_placeholder {
                        self.sheet.slots[block_idx] = old_slot;
                    }
                }
                Some(old_slot) => {
                    let guess = (old_slot.size() * scale).round() / scale;
                    let estimated = old_slot.estimated && old_slot.height.is_none();
                    let meta = paged.then(|| Rc::new(self.block_meta(block, hint, f32::from(collapse))));
                    self.sheet.slots[block_idx] = Slot {
                        id: old_slot.id,
                        stamp,
                        height: None,
                        guess,
                        estimated,
                        cuts: None,
                        meta,
                        marks: None,
                        splits: None,
                    };
                }
                None => {
                    let guess = if paged {
                        self.guess_height(block, BreakHint::default(), collapse, self.page_block_width(block_idx))
                    } else {
                        self.guess_height(block, hint, collapse, width)
                    };
                    let guess = (guess * scale).round() / scale;
                    let meta = paged.then(|| Rc::new(self.block_meta(block, hint, f32::from(collapse))));
                    self.sheet.slots[block_idx] = Slot {
                        id,
                        stamp,
                        height: None,
                        guess,
                        estimated: true,
                        cuts: None,
                        meta,
                        marks: None,
                        splits: None,
                    };
                }
            }
        }
        self.sheet.doc = Some(doc_key);
        self.sheet.last_text_seq = self.editor.text_seq();
        true
    }

    fn block_stamp(&self, i: usize, block: &Block, hint: BreakHint, collapse: Pixels, block_of: Option<&mut HashMap<String, usize>>) -> u64 {
        let doc = self.editor.rich();
        let original = self.editor.original_view;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match block {
            Block::Paragraph(id) => {
                if let Some(map) = block_of {
                    map.insert(id.clone(), i);
                }
                match self.editor.paragraph(id) {
                    Some(p) => sheet::hash_paragraph(&mut h, p, original),
                    None => id.hash(&mut h),
                }
                self.hash_pictures(&mut h, id);
                // The drop cap it draws, or that it is one drawn by the next.
                if let Some(p) = self.sheet.drops.get(id).and_then(|cap| self.editor.paragraph(cap)) {
                    sheet::hash_paragraph(&mut h, p, original);
                }
                (self.sheet.dropped.contains(id), self.sheet.rules.contains(id)).hash(&mut h);
                (hint.before, hint.after).hash(&mut h);
            }
            Block::Table(id) => {
                if let Some(table) = doc.tables.iter().find(|t| &t.id == id) {
                    self.hash_table(&mut h, table, i, block_of, 0);
                }
            }
        }
        f32::from(collapse).to_bits().hash(&mut h);
        h.finish()
    }

    /// A paragraph's pictures as its height depends on them: size and place in the line.
    fn hash_pictures(&self, h: &mut std::collections::hash_map::DefaultHasher, id: &str) {
        let doc = self.editor.rich();
        for &picture in self.sheet.pictures.get(id).map(Vec::as_slice).unwrap_or_default() {
            let picture = &doc.images[picture];
            (&picture.id, picture.width_points.to_bits(), picture.height_points.to_bits(), picture.inline_offset).hash(h);
        }
    }

    /// What a table's height depends on: its looks, its cells' paragraphs
    /// and pictures, and the tables inside its cells. Every paragraph in it
    /// is in block `block`.
    fn hash_table(&self, h: &mut std::collections::hash_map::DefaultHasher, table: &Table, block: usize, mut block_of: Option<&mut HashMap<String, usize>>, depth: usize) {
        let doc = self.editor.rich();
        let original = self.editor.original_view;
        sheet::hash_debug(h, &table.display);
        for row in &table.rows {
            row.cells.len().hash(h);
            for cell in &row.cells {
                sheet::hash_debug(h, &cell.display);
                cell.paragraph_ids.len().hash(h);
                for pid in &cell.paragraph_ids {
                    if let Some(map) = block_of.as_deref_mut() {
                        map.insert(pid.clone(), block);
                    }
                    if let Some(p) = self.editor.paragraph(pid) {
                        sheet::hash_paragraph(h, p, original);
                    }
                    self.hash_pictures(h, pid);
                }
                cell.blocks.len().hash(h);
                for inner in &cell.blocks {
                    if let Block::Table(tid) = inner
                        && depth < MAX_TABLE_DEPTH
                        && let Some(t) = doc.tables.iter().find(|t| &t.id == tid)
                    {
                        tid.hash(h);
                        self.hash_table(h, t, block, block_of.as_deref_mut(), depth + 1);
                    }
                }
            }
        }
    }

    /// Bring the sheet up to date: read the blocks again after the document
    /// or the look changed, and take the heights last frame measured.
    fn sync_sheet(&mut self, window: &mut Window) -> Synced {
        let doc_key = (self.editor.generation(), self.editor.rich().paragraphs.as_ptr() as usize, self.editor.original_view);
        let page = match self.mode {
            ViewMode::Page => {
                // Each section's paper and columns; a block's height depends on its column's width.
                let papers_for = (self.editor.structure_generation(), self.editor.splice_seq(), self.zoom.to_bits());
                if self.page.papers_for != Some(papers_for) {
                    (self.page.papers, self.page.geometry) = page::papers(self.editor.rich(), self.zoom);
                    self.page.papers_for = Some(papers_for);
                }
                [page::papers_key(&self.page.papers), 0, 0]
            }
            ViewMode::Continuous => [0; 3],
        };
        let look_key = (self.zoom.to_bits(), self.mode, page);
        let keys = (doc_key, look_key);
        let look_changed = self.sheet.look != Some(look_key);
        let changed = self.sheet.doc != Some(doc_key)
            || self.sheet.last_structure != Some(self.editor.structure_generation())
            || look_changed;
        let frame = (f32::from(window.viewport_size().width).to_bits(), self.outline, self.tool.is_some(), self.scroll.max_offset().y > px(0.5));
        let old_frame = self.sheet.frame.replace(frame);
        // A zoom step scales every height by the zoom where the text's width
        // scales with it: in Page view on the same page, and in a continuous
        // column held at its 960 px cap before and after.
        let old_look = self.sheet.look;
        let capped = |zoom: f32, width: Option<f32>| width.is_some_and(|w| (w - (960.0 - 64.0) * zoom).abs() < 0.5);
        let scaled = old_look.is_some_and(|(zoom, mode, page_was)| {
            mode == self.mode
                && page_was == page
                && (mode == ViewMode::Page || (capped(f32::from_bits(zoom), self.sheet.width) && self.room(old_frame, frame) >= 960.0 * self.zoom + 8.0))
        });
        if changed && (look_changed || !self.try_update_sheet_blocks(doc_key, window)) {
            self.rebuild_sheet(doc_key, look_key, window);
        }
        // Last frame's heights, when it was drawn from this same document and look.
        let measured = std::mem::take(&mut *self.measured.borrow_mut());
        let mut resized = false;
        let mut moved = false;
        if measured.keys == Some(keys) {
            for (i, width, height, cuts, marks, splits) in measured.blocks {
                if self.mode == ViewMode::Page {
                    // Each section has its own column width (view_page.rs).
                    if let Some(slot) = self.sheet.slots.get_mut(i)
                        && (slot.height != Some(height) || slot.cuts != cuts || slot.marks != marks || slot.splits != splits)
                    {
                        slot.height = Some(height);
                        slot.cuts = cuts;
                        slot.marks = marks;
                        slot.splits = splits;
                        moved = true;
                    }
                    continue;
                }
                moved = true;
                if self.sheet.width.is_none_or(|w| (w - width).abs() > 0.01) {
                    // The sheet changed width: heights taken at the old one are only guesses now.
                    resized |= self.sheet.width.is_some();
                    for slot in &mut self.sheet.slots {
                        if let Some(h) = slot.height.take() {
                            slot.guess = h;
                            slot.estimated = true;
                        }
                    }
                    self.sheet.width = Some(width);
                }
                if let Some(slot) = self.sheet.slots.get_mut(i) {
                    slot.height = Some(height);
                }
            }
        }
        self.measured.borrow_mut().keys = Some(keys);
        Synced { changed, look_changed, measured: moved, resized, old_frame, frame, scaled, old_look }
    }

    /// Bring the sheet up to date and pick this frame's blocks.
    fn plan_sheet(&mut self, window: &mut Window) -> Vec<Piece> {
        // From Page view, the text at the view's top, held across the
        // switch: the pages' margins and gaps leave the scroll offset elsewhere.
        let from_page = self.sheet.look.is_some_and(|(_, mode, _)| mode == ViewMode::Page);
        let switched = if from_page { self.page_switch_anchor() } else { None };
        let Synced { changed, look_changed, resized, old_frame, frame, scaled, old_look, .. } = self.sync_sheet(window);
        let capped = |zoom: f32, width: Option<f32>| width.is_some_and(|w| (w - (960.0 - 64.0) * zoom).abs() < 0.5);
        // The room floating objects keep above some blocks, counted on top
        // of the blocks' heights (view_float.rs).
        let with_floats = self.place_floats();
        // Every object is drawn until this frame's view is known below.
        self.sheet.floats.view = None;
        // The continuous column may be about to change width: its blocks are laid out again.
        let reframed = self.mode == ViewMode::Continuous
            && old_frame.is_some_and(|old| old != frame && !(capped(self.zoom, self.sheet.width) && self.room(Some(old), frame) >= 960.0 * self.zoom + 8.0));
        // Hold the view still while estimates above it become heights. What
        // holds is the caret's block after a reveal, which scrolled to it as
        // last frame laid it out, and otherwise the block at the view's top
        // as last frame laid it out, wherever the scroll has moved since.
        let floated = std::mem::take(&mut self.sheet.floated);
        let revealed = self.revealed.take();
        // The switch's frame places the point from estimates; the next, from
        // the heights that frame measured. Another change in between drops it.
        let hold = match switched {
            Some(_) => switched,
            None if changed || resized => None,
            None => self.sheet.switched,
        };
        self.sheet.switched = switched;
        if let Some((block, share, below)) = hold {
            let slots = with_floats.as_deref().unwrap_or(&self.sheet.slots);
            if let Some(&top) = sheet::tops(slots).get(block) {
                let y = top + share * slots.get(block).map_or(0.0, Slot::size);
                let mut offset = self.scroll.offset();
                offset.y = px((-(y - below + self.content_top())).min(0.0));
                self.scroll.set_offset(offset);
            }
        } else if !changed && !resized {
            let slots = with_floats.as_deref().unwrap_or(&self.sheet.slots);
            let top = -f32::from(self.scroll.offset().y) - self.content_top();
            let anchor = revealed.unwrap_or_else(|| sheet::anchor_at(slots, &floated, top));
            let shift = sheet::settled_shift(&floated, slots, anchor);
            if shift != 0.0 {
                let mut offset = self.scroll.offset();
                offset.y -= px(shift);
                self.scroll.set_offset(offset);
            }
        }
        self.sheet.caret = self.sheet.block_of.get(self.editor.focus.paragraph_id.as_str()).copied();
        self.sheet.cover = None;
        // After a zoom, a view-mode, a page or a width change every height is
        // an estimate, and the frame lays blocks out again in the flow so the
        // view lands where it did when every block was drawn. A zoom step's
        // estimates are its old heights scaled, exact enough that the blocks
        // above the view suffice. Any other change leaves estimates that may
        // be far off (a wider column's lines are fewer), so which blocks the
        // view will show is not known before layout: every block is laid out
        // again, as every frame did before (ENG-9512).
        let estimated = (look_changed && old_look.is_some() && !scaled) || reframed || (resized && self.sheet.slots.iter().any(|s| s.height.is_none()));
        // The first frame has nothing above the view to lay out.
        let above = look_changed && !estimated;
        if estimated {
            // Their heights take the estimates' place next frame.
            window.request_animation_frame();
            return (0..self.sheet.slots.len()).map(Piece::Draw).collect();
        }
        #[cfg(test)]
        if self.draw_all {
            return (0..self.sheet.slots.len()).map(Piece::Draw).collect();
        }
        let bounds = self.scroll.bounds();
        let height = if bounds.size.height > px(0.) { f32::from(bounds.size.height) } else { f32::from(window.viewport_size().height) };
        let top = -f32::from(self.scroll.offset().y) - self.content_top();
        self.sheet.floats.view = Some((top..top + height, (height * 0.5).max(200.0)));
        let near: Vec<usize> = [&self.editor.focus.paragraph_id, &self.editor.anchor.paragraph_id]
            .into_iter()
            .filter_map(|id| self.sheet.block_of.get(id.as_str()).copied())
            .collect();
        // A caret about to be revealed far from the view has a screen laid
        // out either way of it (more, if the reveal found that too little),
        // so the text the reveal scrolls to is laid out as the reveal sees it.
        let far = if self.reveal.get() { height * self.reveal_reach.get() } else { 0.0 };
        let slots = with_floats.as_deref().unwrap_or(&self.sheet.slots);
        let plan = sheet::plan_from(slots, top..top + height, (height * 0.5).max(200.0), &near, far, sheet::MEASURE_PER_FRAME, above);
        self.sheet.cover = plan.cover;
        self.sheet.floated = sheet::floated(&plan.pieces, slots);
        if plan.more {
            window.request_animation_frame();
        }
        plan.pieces
    }

    /// Electron's `.docs-word-outline` (`document-workspace.css`): 165 px
    /// on the surface colour, padding 18 by 10, a 10 px muted label with
    /// 10 below it, then one 11 px button per heading at full width with
    /// the workspace buttons' 6 by 9 padding, 1 px transparent border and
    /// 6 px corners. Every level sits at the same indent, and no headings
    /// shows only the label.
    fn render_outline(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let headings: Vec<(String, String)> = self
            .editor
            .rich()
            .paragraphs
            .iter()
            .filter(|p| layout::is_heading(p))
            .map(|p| (p.id.clone(), if p.text.is_empty() { "Empty heading".into() } else { p.text.clone() }))
            .collect();
        v_flex()
            .id("word-outline")
            .w(px(OUTLINE_WIDTH))
            .h_full()
            .flex_none()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .px(px(10.))
            .py(px(18.))
            .child(
                div()
                    .text_size(px(10.))
                    .line_height(px(10. * OUTLINE_LINE_HEIGHT))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.muted_foreground)
                    .mb(px(10.))
                    .child("Outline"),
            )
            .children(headings.into_iter().enumerate().map(|(i, (id, label))| {
                div()
                    .id(("outline", i))
                    .w_full()
                    .px(px(9.))
                    .py(px(6.))
                    .border_1()
                    .border_color(transparent_black())
                    .rounded(px(6.))
                    .text_size(px(11.))
                    .line_height(px(11. * OUTLINE_LINE_HEIGHT))
                    .text_color(theme.foreground)
                    .cursor_pointer()
                    .hover(|d| d.bg(theme.accent))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.editor.set_caret(TextPosition { paragraph_id: id.clone(), offset: 0 }, false);
                        this.reveal.set(true);
                        this.focus.focus(window, cx);
                        this.changed(window, cx);
                    }))
            }))
    }

    /// Electron's banners in its order: `.docs-tracking-banner` notes in the
    /// status blue, then `.docs-warning` in yellow and `.docs-error` in red,
    /// both on the surface color.
    fn banners(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let note = |text: String| {
            div().px(px(16.)).py(px(7.)).text_size(px(11.)).border_b_1().border_color(theme.border).text_color(theme.info).child(text).into_any_element()
        };
        let strip = |color: Hsla| div().px(px(20.)).py(px(10.)).text_size(px(12.)).line_height(px(19.2)).border_b_1().border_color(theme.border).bg(theme.muted).text_color(color);
        let editor = &self.editor;
        let doc = editor.rich();
        let mut out = Vec::new();
        if editor.tracking {
            let author = if editor.review_author.trim().is_empty() { "an author is required".to_string() } else { editor.review_author.clone() };
            out.push(note(format!("Tracking paragraph text as {author}. Formatting, layout and inserted content are not tracked.")));
        }
        if editor.original_view {
            out.push(note("Original text view. Switch to Final text to edit.".into()));
        }
        if !editor.tracking && !doc.revisions.is_empty() {
            out.push(note("Paragraphs with pending revisions are read-only until you accept/reject them or enable same-author paragraph tracking.".into()));
        }
        if !doc.can_edit && !editor.host_read_only {
            let name = if doc.format == Format::Docx { "Word".to_string() } else { format!("{:?}", doc.format).to_uppercase() };
            // Electron offers Export here; Markie RS has no export yet, and
            // Save never writes a read-only document.
            out.push(strip(theme.warning).child(format!("Read-only to protect unsupported {name} features. Saving keeps the unchanged original.")).into_any_element());
        }
        if doc.can_edit
            && !editor.host_read_only
            && !self.locked_note_closed
            && let Some(text) = crate::editor::locked_note(doc)
        {
            out.push(
                strip(theme.muted_foreground)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_1().child(text))
                    .child(Button::new("close-locked-note").xsmall().ghost().label("Dismiss").on_click(cx.listener(|this, _, window, cx| {
                        this.locked_note_closed = true;
                        this.changed(window, cx);
                    })))
                    .into_any_element(),
            );
        }
        if let Some(error) = &editor.error {
            out.push(
                strip(theme.danger)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_1().child(error.clone()))
                    .child(Button::new("dismiss-error").xsmall().ghost().label("Dismiss").on_click(cx.listener(|this, _, window, cx| {
                        this.editor.error = None;
                        this.changed(window, cx);
                    })))
                    .into_any_element(),
            );
        }
        out
    }

    /// Electron's zoom presets: one step at a time from the nearest preset.
    fn step_zoom(&mut self, direction: i32, cx: &mut Context<Self>) {
        const STEPS: [f32; 8] = [0.5, 0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 2.0];
        let nearest = (0..STEPS.len()).min_by(|a, b| (STEPS[*a] - self.zoom).abs().total_cmp(&(STEPS[*b] - self.zoom).abs())).unwrap_or(3);
        let next = STEPS[(nearest as i32 + direction).clamp(0, STEPS.len() as i32 - 1) as usize];
        self.zoom = next;
        cx.emit(WordViewEvent::Zoom(next));
        cx.notify();
    }

    /// The field shows the selection's size, or empty under its Auto or
    /// Mixed placeholder, unless the person is typing in it.
    fn sync_size_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.size_field.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        let format = self.editor.selection_format();
        let (value, placeholder) = match &format.font_size_points {
            Common::Value(Some(points)) => (trim_size(*points), "Auto"),
            Common::Mixed => (String::new(), "Mixed"),
            _ => (String::new(), "Auto"),
        };
        self.size_field.update(cx, |field, cx| {
            if field.value().as_ref() as &str != value.as_str() {
                field.set_value(value, window, cx);
            }
            field.set_placeholder(placeholder, window, cx);
        });
    }

    fn set_size(&mut self, points: f64, window: &mut Window, cx: &mut Context<Self>) {
        if (1.0..=400.0).contains(&points) {
            self.editor.format_selection(RunFormat { font_size_points: Some(Some(points)), ..Default::default() });
        }
        self.edited(window, cx);
    }

    fn open_picker(&mut self, picker: Picker, position: Point<Pixels>, _: &mut Window, cx: &mut Context<Self>) {
        self.picker = Some((picker, position));
        cx.notify();
    }

    fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((picker, _)) = self.picker.take() else { return };
        match picker {
            Picker::Style(styles) => {
                if let Some((id, _)) = styles.get(index) {
                    self.editor.set_paragraph_style((!id.is_empty()).then_some(id.as_str()));
                }
            }
            Picker::Font(fonts) => {
                let family = if index == 0 { None } else { fonts.get(index - 1).cloned() };
                self.editor.format_selection(RunFormat { font_family: Some(family), ..Default::default() });
            }
            Picker::Colour => {
                if let Some((_, color)) = TEXT_COLOURS.get(index) {
                    self.editor.format_selection(RunFormat { color: Some(color.map(str::to_string)), ..Default::default() });
                }
            }
        }
        self.focus.focus(window, cx);
        self.edited(window, cx);
    }

    /// The open style, font or color list, under the pointer like a native select.
    fn render_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (picker, position) = self.picker.as_ref()?;
        let theme = cx.theme().clone();
        let format = self.editor.selection_format();
        let items: Vec<(String, bool)> = match picker {
            Picker::Style(styles) => {
                let current = self.editor.paragraph(&self.editor.focus.paragraph_id).and_then(|p| p.style_id.clone()).unwrap_or_default();
                styles.iter().map(|(id, label)| (label.clone(), *id == current)).collect()
            }
            Picker::Font(fonts) => {
                let current = format.font_family.value().cloned().flatten();
                let placeholder = if format.font_family == Common::Mixed { "Mixed fonts" } else { "Inherited font" };
                std::iter::once((placeholder.to_string(), current.is_none())).chain(fonts.iter().map(|f| (f.clone(), current.as_deref() == Some(f)))).collect()
            }
            Picker::Colour => TEXT_COLOURS.iter().map(|(label, _)| (label.to_string(), false)).collect(),
        };
        Some(
            deferred(
                anchored().position(*position).snap_to_window_with_margin(px(8.)).child(
                    v_flex()
                        .id("word-picker")
                        .occlude()
                        .min_w(px(160.))
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .p(px(4.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .shadow_lg()
                        .text_size(px(12.))
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.picker = None;
                            cx.notify();
                        }))
                        .children(items.into_iter().enumerate().map(|(index, (label, checked))| {
                            h_flex()
                                .id(("word-pick", index))
                                .gap(px(6.))
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(4.))
                                .hover(|s| s.bg(theme.accent))
                                .child(div().w(px(12.)).child(if checked { "✓" } else { "" }))
                                .child(label)
                                .on_click(cx.listener(move |this, _, window, cx| this.pick(index, window, cx)))
                        })),
                ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    /// Font families offered by the font picker: defaults plus any family used
    /// in the document. Built lazily when the picker opens rather than per frame.
    fn document_fonts(&self) -> Vec<String> {
        let defaults = ["Arial", "Calibri", "Georgia", "Times New Roman", "Helvetica"];
        let mut fonts: Vec<String> = defaults.iter().map(|s| (*s).to_string()).collect();
        let mut seen: HashSet<&str> = defaults.into_iter().collect();
        for paragraph in &self.editor.rich().paragraphs {
            for run in &paragraph.runs {
                if let Some(family) = run.resolved_style.as_ref().unwrap_or(&run.style).font_family.as_deref()
                    && seen.insert(family)
                {
                    fonts.push(family.to_string());
                }
            }
        }
        fonts
    }

    /// Electron's `FormattingToolbar` as the Word editor configures it: the
    /// page setup and spacing buttons, history, zoom, style and font
    /// pickers, size, marks, color, insert, lists, alignment and clear. Groups
    /// that do not fit move into the More menu in Electron's order.
    fn toolbar(&self, available: &[&'static str], cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let format = self.editor.selection_format();
        let caps = self.editor.capabilities();
        let docx = self.editor.is_docx();
        let editable = self.editor.can_mutate();
        let can_format = self.editor.can_format_runs() && self.tool.is_none();
        let paragraph = self.editor.paragraph(&self.editor.focus.paragraph_id).cloned();
        let list = paragraph.as_ref().and_then(|p| p.list_kind);
        let align = paragraph.as_ref().and_then(|p| p.alignment.clone()).unwrap_or_else(|| "left".into());
        let can_paragraph = available.contains(&"format-align-left");
        let width = self.toolbar_width.get();

        // Group widths and the fitting rule from formatting-toolbar.tsx.
        let start_width = if caps.page_layout || caps.paragraph_formatting { 60.0 + 2.0 } else { 0.0 };
        let groups: [(&str, f32); 10] = [
            ("selectors", if docx { 114.0 } else { 0.0 } + 106.0),
            ("colour", 40.0),
            ("lists", if docx { 60.0 } else { 0.0 }),
            ("alignment", 90.0),
            ("history", 60.0),
            ("insert", if docx { 60.0 } else { 0.0 }),
            ("clear", 30.0),
            ("size", 60.0),
            ("output", if self.history { 30.0 } else { 0.0 }),
            ("view", 100.0),
        ];
        let primary = 40.0 + 90.0;
        let full = 16.0 + start_width + primary + groups.iter().map(|g| g.1).sum::<f32>() + if docx { 64.0 } else { 36.0 } + 60.0;
        let compact = width > 0.0 && width < full;
        let primary_over = compact && width - 16.0 - start_width - 30.0 < primary;
        let mut room = width - 16.0 - start_width - if primary_over { 0.0 } else { primary } - 30.0;
        let mut over: Vec<&str> = Vec::new();
        if compact {
            for (name, size) in groups {
                if size <= room {
                    room -= size;
                } else {
                    over.push(name);
                }
            }
        }
        let over = |name: &str| over.contains(&name);
        let in_menu = |name: &str| if name == "primary" { primary_over } else { over(name) };

        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let hover = theme.accent.opacity(0.4);
        let active_bg = theme.accent;
        let button = |id: &'static str, icon: Option<&'static [u8]>, glyph: Option<AnyElement>, label: &'static str, active: bool, enabled: bool, menu: bool| {
            div()
                .id(id)
                .h(px(28.))
                .min_w(px(28.))
                .px(px(6.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .rounded(px(4.))
                .text_size(px(11.))
                .text_color(if active { fg } else { muted })
                .when(active, |d| d.bg(active_bg))
                .when(enabled && !active, |d| d.hover(move |s| s.bg(hover).text_color(fg)))
                .when(!enabled, |d| d.opacity(0.35))
                .when_some(icon, |d, bytes| d.child(svg().data(bytes).size(px(15.)).flex_none().text_color(if active { fg } else { muted })))
                .children(glyph)
                .when(menu, |d| d.child(label))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        };
        let command = |this: &mut Self, id: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            this.overflow_open = false;
            this.command(id, window, cx);
            this.focus.focus(window, cx);
        };
        let action = |id: &'static str, icon: &'static [u8], label: &'static str, active: bool, menu: bool, cx: &mut Context<Self>| {
            let enabled = available.contains(&id);
            button(id, Some(icon), None, label, active, enabled, menu).when(enabled, |d| d.on_click(cx.listener(move |this, _, window, cx| command(this, id, window, cx))))
        };
        let divider = || div().w(px(1.)).h(px(20.)).mx(px(4.)).flex_none().bg(theme.border);
        let mark = |text: &'static str, weight: FontWeight, italic: bool, underline: bool| {
            div()
                .text_size(px(13.))
                .font_weight(weight)
                .when(italic, |d| d.italic().font_family("Georgia"))
                .when(underline, |d| d.underline())
                .child(text)
                .into_any_element()
        };
        // `.markie-overlay-field`: 7 px corners, the page mixed 18% toward
        // the surface (the plain page in light mode, with the border 14%
        // toward the ink), and the ink for whatever the select shows, its
        // placeholder option included.
        let (field_bg, field_border) = overlay_field_colors(theme.background, theme.muted, theme.border, fg, theme.mode.is_dark());
        // Electron dims a disabled style picker, but not the font picker or
        // the size field: their classes have no disabled opacity.
        let field = |id: &'static str, width: f32, label: String, _placeholder: bool, dim: bool| {
            div()
                .id(id)
                .w(px(width))
                .h(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .pl(px(6.))
                .pr(px(4.))
                .rounded(px(7.))
                .border_1()
                .border_color(field_border)
                .bg(field_bg)
                .text_size(px(11.))
                .text_color(fg)
                .when(dim, |d| d.opacity(0.35))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
                .child(svg().data(icons::CHEVRON).size(px(12.)).flex_none().text_color(fg))
        };

        // Each group as a list of elements, in render order.
        let mut row: Vec<(&str, AnyElement)> = Vec::new();
        let weak = cx.entity().downgrade();
        if caps.page_layout {
            let enabled = self.tool.map_or(available.contains(&"layout-page-setup"), |t| t == Tool::Page);
            row.push((
                "start",
                button("word-page-setup", Some(icons::PAGE_SETUP), None, "Page setup", self.tool == Some(Tool::Page), enabled, false)
                    .when(enabled, |d| {
                        d.on_click(cx.listener(|this, _, window, cx| {
                            if this.tool == Some(Tool::Page) { this.tool = None; this.changed(window, cx) } else { this.command("layout-page-setup", window, cx) }
                        }))
                    })
                    .into_any_element(),
            ));
        }
        if caps.paragraph_formatting {
            let enabled = self.tool.map_or(available.contains(&"layout-paragraph-spacing"), |t| t == Tool::Spacing);
            row.push((
                "start",
                button("word-spacing", Some(icons::SPACING), None, "Paragraph spacing", self.tool == Some(Tool::Spacing), enabled, false)
                    .when(enabled, |d| {
                        d.on_click(cx.listener(|this, _, window, cx| {
                            if this.tool == Some(Tool::Spacing) { this.tool = None; this.changed(window, cx) } else { this.command("layout-paragraph-spacing", window, cx) }
                        }))
                    })
                    .into_any_element(),
            ));
        }
        let menu = in_menu("history");
        let undo = editable && self.editor.can_undo();
        let redo = editable && self.editor.can_redo();
        row.push(("history", button("word-undo", Some(icons::UNDO), None, "Undo", false, undo, menu).when(undo, |d| d.on_click(cx.listener(|this, _, window, cx| this.on_undo(&WordUndo, window, cx)))).into_any_element()));
        row.push(("history", button("word-redo", Some(icons::REDO), None, "Redo", false, redo, menu).when(redo, |d| d.on_click(cx.listener(|this, _, window, cx| this.on_redo(&WordRedo, window, cx)))).into_any_element()));
        if self.history {
            let menu = in_menu("output");
            row.push(("output", button("word-history", Some(icons::HISTORY), None, "History", false, true, menu).on_click(cx.listener(|_, _, _, cx| cx.emit(WordViewEvent::History))).into_any_element()));
        }
        if !compact {
            row.push(("history", divider().into_any_element()));
        }
        let menu = in_menu("view");
        row.push(("view", button("word-zoom-out", Some(icons::ZOOM_OUT), None, "Zoom out", false, true, menu).on_click(cx.listener(|this, _, _, cx| this.step_zoom(-1, cx))).into_any_element()));
        row.push(("view", div().w(px(38.)).flex_none().text_center().text_size(px(11.)).text_color(muted).child(format!("{}%", (self.zoom * 100.0).round())).into_any_element()));
        row.push(("view", button("word-zoom-in", Some(icons::ZOOM_IN), None, "Zoom in", false, true, menu).on_click(cx.listener(|this, _, _, cx| this.step_zoom(1, cx))).into_any_element()));
        if !compact {
            row.push(("view", divider().into_any_element()));
        }
        let selector_width = if compact { 112.0 } else { 140.0 };
        if docx {
            let style_id = paragraph.as_ref().and_then(|p| p.style_id.clone()).unwrap_or_default();
            let mut styles: Vec<(String, String)> = vec![
                (String::new(), "Default paragraph".into()),
                ("Normal".into(), "Normal".into()),
                ("Heading1".into(), "Heading 1".into()),
                ("Heading2".into(), "Heading 2".into()),
                ("Heading3".into(), "Heading 3".into()),
            ];
            for style in &self.editor.rich().styles {
                let label = if style.name.is_empty() { style.id.clone() } else { style.name.clone() };
                match styles.iter_mut().find(|(id, _)| *id == style.id) {
                    Some(entry) => entry.1 = label,
                    None => styles.push((style.id.clone(), label)),
                }
            }
            if !styles.iter().any(|(id, _)| *id == style_id) {
                styles.push((style_id.clone(), style_id.clone()));
            }
            let label = styles.iter().find(|(id, _)| *id == style_id).map(|s| s.1.clone()).unwrap_or_default();
            let enabled = can_paragraph && caps.named_styles && self.tool.is_none();
            let weak = weak.clone();
            row.push((
                "selectors",
                field("word-style", if compact { 112.0 } else { 140.0 }, label, false, !enabled)
                    .when(enabled, |d| {
                        d.on_click(move |event, window, cx| {
                            let styles = styles.clone();
                            let weak = weak.clone();
                            let position = event.position();
                            window.defer(cx, move |window, cx| {
                                if let Some(view) = weak.upgrade() {
                                    view.update(cx, |this, cx| this.open_picker(Picker::Style(styles), position, window, cx));
                                }
                            });
                        })
                    })
                    .into_any_element(),
            ));
        }
        let (font_label, font_placeholder) = match &format.font_family {
            Common::Mixed => ("Mixed fonts".to_string(), true),
            Common::Value(Some(family)) => (family.clone(), false),
            _ => ("Inherited font".to_string(), true),
        };
        {
            let weak = weak.clone();
            row.push((
                "selectors",
                field("word-font", selector_width, font_label, font_placeholder, false)
                    .when(can_format, |d| {
                        d.on_click(move |event, window, cx| {
                            let weak = weak.clone();
                            let position = event.position();
                            window.defer(cx, move |window, cx| {
                                if let Some(view) = weak.upgrade() {
                                    view.update(cx, |this, cx| {
                                        let fonts = this.document_fonts();
                                        this.open_picker(Picker::Font(fonts), position, window, cx);
                                    });
                                }
                            });
                        })
                    })
                    .into_any_element(),
            ));
        }
        let size = match &format.font_size_points {
            Common::Value(Some(points)) => Some(*points),
            _ => None,
        };
        let size_tip = "Size of the selected text";
        let menu = in_menu("size");
        let smaller = can_format && size.is_some_and(|s| s > 1.0);
        let larger = can_format && size.is_some_and(|s| s < 400.0);
        row.push((
            "size",
            button("word-size-down", Some(icons::MINUS), None, "Decrease font size", false, smaller, menu)
                .when(smaller, |d| d.on_click(cx.listener(move |this, _, window, cx| this.set_size(size.unwrap_or(12.0) - 1.0, window, cx))))
                .into_any_element(),
        ));
        row.push((
            "primary",
            // `markie-overlay-field text-[11px] h-7 w-[38px] text-center` on
            // an `<input type="number">`: Chromium keeps room for the spin
            // button at the right, so the number centres in what is left,
            // with the line centred in the field.
            div()
                .id("word-size-field")
                .w(px(38.))
                .h(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .rounded(px(7.))
                .border_1()
                .border_color(field_border)
                .bg(field_bg)
                .text_size(px(11.))
                .text_color(if size.is_some() { fg } else { muted })
                .when(!can_format, |d| d.opacity(0.5))
                // No tooltip on touch (iPad): a tap would leave it on screen.
                .when(!cfg!(target_os = "ios"), |d| d.tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(size_tip).build(window, cx)))
                .child(
                    Input::new(&self.size_field)
                        .appearance(false)
                        .xsmall()
                        .text_center()
                        .text_size(px(11.))
                        .pl(px(0.))
                        .pr(px(NUMBER_SPIN_WIDTH))
                        .disabled(!can_format),
                )
                .into_any_element(),
        ));
        row.push((
            "size",
            button("word-size-up", Some(icons::PLUS), None, "Increase font size", false, larger, menu)
                .when(larger, |d| d.on_click(cx.listener(move |this, _, window, cx| this.set_size(size.unwrap_or(12.0) + 1.0, window, cx))))
                .into_any_element(),
        ));
        if !compact {
            row.push(("size", divider().into_any_element()));
        }
        let menu = in_menu("primary");
        for (id, glyph, label, active) in [
            ("format-bold", mark("B", FontWeight::BOLD, false, false), "Bold", format.bold.value() == Some(&true)),
            ("format-italic", mark("I", FontWeight::NORMAL, true, false), "Italic", format.italic.value() == Some(&true)),
            ("format-underline", mark("U", FontWeight::NORMAL, false, true), "Underline", format.underline.value() == Some(&true)),
        ] {
            let enabled = can_format;
            row.push(("primary", button(id, None, Some(glyph), label, active, enabled, menu).when(enabled, |d| d.on_click(cx.listener(move |this, _, window, cx| command(this, id, window, cx)))).into_any_element()));
        }
        {
            let weak = weak.clone();
            row.push((
                "colour",
                // A `<label>` with `px-1 gap-0.5`: the 13 px "A" and a
                // 14 px wide select showing ▾ at its left.
                button("word-colour", None, Some(h_flex().gap(px(2.)).child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("A")).child(div().w(px(14.)).flex_none().text_size(px(10.)).child("▾")).into_any_element()), "Text colour", false, can_format, in_menu("colour"))
                    .px(px(4.))
                    .when(can_format, |d| {
                        d.on_click(move |event, window, cx| {
                            let weak = weak.clone();
                            let position = event.position();
                            window.defer(cx, move |window, cx| {
                                if let Some(view) = weak.upgrade() {
                                    view.update(cx, |this, cx| this.open_picker(Picker::Colour, position, window, cx));
                                }
                            });
                        })
                    })
                    .into_any_element(),
            ));
        }
        if docx {
            if !compact {
                row.push(("insert", divider().into_any_element()));
            }
            let menu = in_menu("insert");
            row.push(("insert", action("insert-link", icons::LINK, "Insert link", false, menu, cx).into_any_element()));
            row.push(("insert", action("insert-picture", icons::IMAGE, "Insert image", false, menu, cx).into_any_element()));
        }
        if !compact {
            row.push(("lists", divider().into_any_element()));
        }
        if docx {
            let menu = in_menu("lists");
            row.push(("lists", action("format-bullets", icons::BULLETS, "Bullet list", list == Some(markie_office::model::ListKind::Bullet), menu, cx).into_any_element()));
            row.push(("lists", action("format-numbering", icons::NUMBERED, "Numbered list", list == Some(markie_office::model::ListKind::Numbered), menu, cx).into_any_element()));
        }
        let menu = in_menu("alignment");
        row.push(("alignment", action("format-align-left", icons::ALIGN_LEFT, "Align left", align == "left", menu, cx).into_any_element()));
        row.push(("alignment", action("format-align-center", icons::ALIGN_CENTER, "Align centre", align == "center", menu, cx).into_any_element()));
        row.push(("alignment", action("format-align-right", icons::ALIGN_RIGHT, "Align right", align == "right", menu, cx).into_any_element()));
        if !compact {
            row.push(("clear", divider().into_any_element()));
        }
        row.push(("clear", action("format-clear", icons::CLEAR, "Clear formatting", false, in_menu("clear"), cx).into_any_element()));

        let mut shown = Vec::new();
        let mut hidden: Vec<(&str, Vec<AnyElement>)> = Vec::new();
        for (group, element) in row {
            if group != "start" && in_menu(group) {
                match hidden.iter_mut().find(|(g, _)| *g == group) {
                    Some((_, items)) => items.push(element),
                    None => hidden.push((group, vec![element])),
                }
            } else {
                shown.push(element);
            }
        }
        let measure = self.toolbar_width.clone();
        h_flex()
            .id("word-toolbar")
            .relative()
            .w_full()
            .min_w_0()
            .flex_none()
            .gap(px(2.))
            .px(px(8.))
            .py(px(4.))
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .child(
                canvas(
                    move |bounds, window, _| {
                        let width = f32::from(bounds.size.width);
                        if (measure.get() - width).abs() > 0.5 {
                            measure.set(width);
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(shown)
            .when(compact, |d| {
                d.child(button("word-more", Some(icons::MORE), None, "More formatting", self.overflow_open, true, false).on_click(cx.listener(|this, _, _, cx| {
                    this.overflow_open = !this.overflow_open;
                    cx.notify();
                })))
            })
            .when(compact && self.overflow_open, |d| {
                d.child(
                    deferred(
                        v_flex()
                            .id("word-more-menu")
                            .occlude()
                            .absolute()
                            .right(px(8.))
                            .top(px(40.))
                            .w(px(320.))
                            .p(px(4.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.secondary)
                            .shadow_lg()
                            .children(hidden.into_iter().map(|(_, items)| {
                                h_flex().flex_wrap().gap(px(4.)).p(px(4.)).border_b_1().border_color(theme.border).children(items)
                            })),
                    )
                    .with_priority(1),
                )
            })
    }

}

impl Render for WordView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        markie_core::render_boundary::project(|| self.project_document(window, cx).into_any_element())
            .unwrap_or_else(|detail| {
                cx.emit(WordViewEvent::RenderFailed(detail));
                div().into_any_element()
            })
    }
}

impl WordView {
    fn project_document(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_images();
        self.sync_size_field(window, cx);
        self.building.borrow_mut().clear();
        let theme = cx.theme().clone();
        let colors = self.page_colors(cx);
        let available = available_commands(&self.editor);
        let sheet = self.render_sheet(&colors, window, cx);
        let content_width = {
            let doc = self.editor.rich();
            let page = if self.mode == ViewMode::Page {
                self.page.papers.iter().map(|p| p.width).fold(doc.page_layout.width_points as f32 * PX_PER_POINT * self.zoom, f32::max)
            } else {
                0.0
            };
            px(page + 60.0)
        };
        let built = Rc::new(RefCell::new(std::mem::take(&mut *self.building.borrow_mut())));

        // Caret and IME, painted after every paragraph has been prepainted.
        let painted = self.painted.clone();
        let reveal = self.reveal.clone();
        let (reach, cover, revealed, caret_block) = (self.reveal_reach.clone(), self.reveal_cover.clone(), self.revealed.clone(), self.sheet.caret);
        let scroll = self.scroll.clone();
        let viewport = self.scroll.clone();
        let entity = cx.entity();
        let focus = self.focus.clone();
        let focused = self.focus.is_focused(window);
        let caret_paragraph = self.editor.focus.paragraph_id.clone();
        let caret_index = self.display_caret();
        // A read-only page has no caret, as Electron's non-editable paragraphs have none.
        let show_caret = focused && self.editor.can_mutate() && (self.editor.is_collapsed() || self.composition.is_some());
        let caret_color = colors.text;
        let overflows = self.scroll.max_offset().y > px(0.5);
        let overflow_scroll = self.scroll.clone();
        let overlay = canvas(
            move |_, window, _| {
                // The scrollbar gutter follows the content's height, which
                // is known only once the page is laid out.
                if (overflow_scroll.max_offset().y > px(0.5)) != overflows {
                    window.request_animation_frame();
                }
                let ready = std::mem::take(&mut *built.borrow_mut());
                *painted.borrow_mut() = ready;
                let caret = painted.borrow().get(&caret_paragraph).map(|p| p.caret(caret_index));
                if reveal.get()
                    && let Some((point, line_height)) = caret
                {
                    let view = scroll.bounds();
                    let mut offset = scroll.offset();
                    let margin = line_height * 2.0;
                    if point.y < view.top() + margin {
                        offset.y += view.top() + margin - point.y;
                    } else if point.y + line_height > view.bottom() - margin {
                        offset.y -= point.y + line_height - (view.bottom() - margin);
                    }
                    let max = scroll.max_offset();
                    offset.y = offset.y.min(px(0.)).max(-max.y.max(px(0.)));
                    // The text that will sit at the view's top, where it is now.
                    let shown_top = f32::from(view.top() - (offset.y - scroll.offset().y));
                    // Around a far caret, only the text this frame laid out is
                    // where it will be next frame (sheet.rs). When estimates
                    // left the top of the coming view unlaid, lay out twice as
                    // far and reveal next frame instead.
                    if cover.get().is_some_and(|top| top > shown_top + 0.5) && reach.get() < 8.0 {
                        reach.set(reach.get() * 2.0);
                        window.request_animation_frame();
                    } else {
                        reveal.set(false);
                        reach.set(1.0);
                        if offset != scroll.offset() {
                            scroll.set_offset(offset);
                            revealed.set(caret_block);
                            window.request_animation_frame();
                        }
                    }
                } else if reveal.replace(false) {
                    // No caret to show: the reveal lapses, as it always has.
                    reach.set(1.0);
                }
                caret
            },
            move |bounds, caret, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                if let Some((point, line_height)) = caret
                    && show_caret
                {
                    let view = viewport.bounds();
                    if point.y + line_height >= view.top() && point.y <= view.bottom() {
                        window.paint_quad(fill(Bounds::new(point, size(px(1.5), line_height)), caret_color));
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let surface = div()
            .id("word-scroll")
            .flex_1()
            .h_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .bg(theme.secondary)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, _| this.dragging = false))
            // The sheet centers with auto margins, which never push a page
            // wider than the window past the left edge; the scroll area grows instead.
            .child(v_flex().min_w_full().min_h_full().w(content_width).p(px(30.)).child(sheet));
        let surface = h_flex().flex_1().h_full().min_w_0().child(surface).when(overflows, |d| d.child(self.scrollbar(cx)));

        let editing = div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo));
        let editing = editing.on_action(cx.listener(|this, _: &WordFind, window, cx| {
            if this.tool.is_none() || this.tool == Some(Tool::Find) {
                this.open_tool(Tool::Find, window, cx);
                cx.notify();
            }
        }));
        let menu = if self.menu_suspended { Vec::new() } else { menu_commands(&self.editor, self.tool) };
        let editing = actions::register_commands(editing, &menu, cx)
            .relative()
            .flex_1()
            .h_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.toolbar(&available, cx))
            .children(self.banners(cx))
            .child(h_flex().flex_1().min_h_0().when(self.outline, |d| d.child(self.render_outline(cx))).child(surface))
            .child(overlay);

        h_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(editing)
            .when_some(self.tool, |d, tool| d.child(self.render_tool(tool, cx)))
            .children(self.render_picker(cx))
    }
}

// On iOS each method answers for the whole document first (ios_input.rs);
// the Mac's input method keeps the focus paragraph.
#[cfg_attr(target_os = "ios", allow(unreachable_code, unused_variables))]
impl EntityInputHandler for WordView {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        #[cfg(target_os = "ios")]
        return self.ios_text_for_range(range, adjusted);
        let display = self.focus_display();
        let bytes = text::utf16_range_to_utf8(&display, range);
        adjusted.replace(text::utf8_range_to_utf16(&display, bytes.clone()));
        Some(display[bytes].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        #[cfg(target_os = "ios")]
        return self.ios_selected_text_range();
        let display = self.focus_display();
        let selection = self.display_selection();
        let reversed = self.composition.is_none() && !self.editor.is_cross() && self.editor.focus.offset < self.editor.anchor.offset;
        Some(UTF16Selection { range: text::utf8_range_to_utf16(&display, selection), reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        #[cfg(target_os = "ios")]
        return self.ios_marked_text_range();
        let c = self.composition.as_ref()?;
        let display = self.focus_display();
        Some(text::utf8_range_to_utf16(&display, c.start..c.start + c.text.len()))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composition.is_some() {
            self.commit_composition();
            self.edited(window, cx);
        }
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, new_text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if new_text.chars().all(|c| c.is_control()) && !new_text.is_empty() {
            return;
        }
        // iOS names the range in the whole document, so it may span
        // paragraphs (ios_input.rs).
        #[cfg(target_os = "ios")]
        if let Some(range) = range.clone().filter(|_| self.composition.is_none() && self.editor.can_mutate()) {
            if let Some((start, end)) = self.ios_positions(range) {
                self.editor.replace_range(start, end, new_text);
                self.edited(window, cx);
            }
            return;
        }
        if let Some(composition) = self.composition.take() {
            self.commit(composition, Some(new_text));
        } else if !self.editor.can_mutate() {
            return;
        } else if let Some(range) = range {
            let shown = self.focus_display();
            let bytes = text::utf16_range_to_utf8(&shown, range);
            let id = self.editor.focus.paragraph_id.clone();
            self.editor.replace_range(
                TextPosition { paragraph_id: id.clone(), offset: bytes.start },
                TextPosition { paragraph_id: id, offset: bytes.end },
                new_text,
            );
        } else {
            self.editor.replace_selection(new_text);
        }
        self.edited(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editor.can_mutate() {
            return;
        }
        // iOS names the range in the whole document: make it the focus
        // paragraph's, which composition works in (ios_input.rs).
        #[cfg(target_os = "ios")]
        let range = match range {
            Some(range) if self.composition.is_none() => self.ios_positions(range).and_then(|(start, end)| {
                let focus = &self.editor.focus.paragraph_id;
                (&start.paragraph_id == focus && &end.paragraph_id == focus)
                    .then(|| text::utf8_range_to_utf16(&self.focus_display(), start.offset..end.offset))
            }),
            other => other,
        };
        let composition = match self.composition.take() {
            Some(mut c) => {
                c.text = new_text.to_string();
                c
            }
            None => {
                if self.editor.is_cross() {
                    self.editor.error = Some("Composition across paragraphs is not supported. The source and selection were preserved.".into());
                    self.changed(window, cx);
                    return;
                }
                let shown = self.focus_display();
                let bytes = match range {
                    Some(range) => text::utf16_range_to_utf8(&shown, range),
                    None => self.display_selection(),
                };
                Composition { paragraph_id: self.editor.focus.paragraph_id.clone(), start: bytes.start, end: bytes.end, text: new_text.to_string(), selected: None }
            }
        };
        if composition.text.is_empty() {
            // A cancelled composition leaves the document as it was.
            let caret = TextPosition { paragraph_id: composition.paragraph_id, offset: composition.start };
            self.editor.select(caret.clone(), caret);
            self.changed(window, cx);
            return;
        }
        let selected = new_selected.map(|r| text::utf16_range_to_utf8(&composition.text, r));
        self.composition = Some(Composition { selected, ..composition });
        self.changed(window, cx);
    }

    fn bounds_for_range(&mut self, range: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        #[cfg(target_os = "ios")]
        return self.ios_bounds_for_range(range);
        let painted = self.focus_painted()?;
        let display = self.focus_display();
        let bytes = text::utf16_range_to_utf8(&display, range);
        let (start, line_height) = painted.caret(bytes.start);
        let end = caret_point(&painted, bytes.end);
        let right = if end.y == start.y && end.x > start.x { end.x } else { start.x + px(1.) };
        Some(Bounds::from_corners(start, point(right, start.y + line_height)))
    }

    /// The line fragments of a range of the focus paragraph, for iOS selection.
    fn selection_bounds_for_range(&mut self, range: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Vec<Bounds<Pixels>> {
        #[cfg(target_os = "ios")]
        return self.ios_selection_rects(range);
        let Some(painted) = self.focus_painted() else { return Vec::new() };
        let display = self.focus_display();
        painted.selection_rects(text::utf16_range_to_utf8(&display, range))
    }

    /// iOS sets the selection inside the focus paragraph: a long press, a
    /// double tap, a handle drag. The Mac sets it with the mouse instead.
    fn set_selected_text_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "ios")]
        return self.ios_set_selected_text_range(range, window, cx);
        if self.composition.is_some() {
            return;
        }
        let display = self.focus_display();
        let bytes = text::utf16_range_to_utf8(&display, range);
        let id = self.editor.focus.paragraph_id.clone();
        self.editor.select(TextPosition { paragraph_id: id.clone(), offset: bytes.start }, TextPosition { paragraph_id: id, offset: bytes.end });
        self.changed(window, cx);
    }

    fn character_index_for_point(&mut self, position: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        #[cfg(target_os = "ios")]
        return self.ios_character_index_for_point(position);
        let painted = self.focus_painted()?;
        let display = self.focus_display();
        Some(text::utf8_to_utf16(&display, index_at(&painted, position)))
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        #[cfg(target_os = "ios")]
        return Some(self.ios_text_length());
        Some(text::utf16_len(&self.focus_display()))
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.editor.can_mutate()
    }
}

/// A size Electron's field accepts: 1 to 400 points in half-point steps.
/// The room Chromium keeps for an `<input type="number">`'s spin button on
/// macOS, measured on Electron 0.9.7's size field (the number's centre sits
/// 7.75 pt left of the field's).
const NUMBER_SPIN_WIDTH: f32 = 15.5;

/// `.markie-overlay-field`'s fill and border: in dark mode the page mixed
/// 18% toward the surface on the theme border; in light mode the page on
/// the border mixed 14% toward the ink.
pub(crate) fn overlay_field_colors(background: Hsla, surface: Hsla, border: Hsla, ink: Hsla, dark: bool) -> (Hsla, Hsla) {
    let mix = |a: Hsla, b: Hsla, share: f32| -> Hsla {
        let (a, b) = (a.to_rgb(), b.to_rgb());
        let at = |x: f32, y: f32| x * (1. - share) + y * share;
        Rgba { r: at(a.r, b.r), g: at(a.g, b.g), b: at(a.b, b.b), a: at(a.a, b.a) }.into()
    };
    if dark { (mix(background, surface, 0.18), border) } else { (background, mix(border, ink, 0.14)) }
}

pub(crate) fn parse_size(text: &str) -> Option<f64> {
    let value: f64 = text.trim().parse().ok()?;
    (value.is_finite() && (1.0..=400.0).contains(&value) && (value * 2.0).fract() == 0.0).then_some(value)
}

fn trim_size(points: f64) -> String {
    let p = (points * 2.0).round() / 2.0;
    if p.fract() == 0.0 { format!("{}", p as i64) } else { format!("{p}") }
}

#[cfg(test)]
mod size_field_tests {
    use super::{parse_size, trim_size};

    #[test]
    fn takes_what_electrons_number_field_takes() {
        assert_eq!(parse_size("12"), Some(12.0));
        assert_eq!(parse_size(" 10.5 "), Some(10.5));
        assert_eq!(parse_size("400"), Some(400.0));
        assert_eq!(parse_size("0.5"), None);
        assert_eq!(parse_size("401"), None);
        assert_eq!(parse_size("10.25"), None);
        assert_eq!(parse_size(""), None);
        assert_eq!(parse_size("abc"), None);
        assert_eq!(parse_size("NaN"), None);
    }

    #[test]
    fn fields_take_electrons_overlay_field_colours() {
        use gpui_kit::{Hsla, rgb};
        let page: Hsla = rgb(0x0a0a0a).into();
        let surface: Hsla = rgb(0x18181b).into();
        let border: Hsla = rgb(0x27272a).into();
        let ink: Hsla = rgb(0xfafafa).into();
        // color-mix(in srgb, var(--background) 82%, var(--surface))
        let (bg, edge) = super::overlay_field_colors(page, surface, border, ink, true);
        let bg = bg.to_rgb();
        assert!((bg.r * 255. - (10. * 0.82 + 24. * 0.18)).abs() < 0.6, "{bg:?}");
        assert_eq!(edge, border);
        let (bg, edge) = super::overlay_field_colors(page, surface, border, ink, false);
        assert_eq!(bg, page);
        assert!((edge.to_rgb().r * 255. - (39. * 0.86 + 250. * 0.14)).abs() < 0.6);
    }

    #[test]
    fn shows_sizes_without_trailing_zeros() {
        assert_eq!(trim_size(12.0), "12");
        assert_eq!(trim_size(10.5), "10.5");
    }
}
