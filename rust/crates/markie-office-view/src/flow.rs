//! A paragraph painter for Word pages, as a browser lays out an inline run of
//! spans: every run keeps its own size, runs share one baseline per line,
//! lines wrap after spaces, and a line can be justified.
//!
//! GPUI's `StyledText` shapes a whole element at one size and has no
//! justified alignment, so the page view paints paragraphs with this instead.
//! Runs of one size are shaped once through the text system's line cache and
//! split at break points, so no glyph is shaped twice in a frame. A paragraph
//! drawn again with the same text, runs and width keeps the last frame's
//! lines (`FlowText::keep`), so scrolling shapes only what comes into view.
//!
//! Word files also get Word's tab stops (`FlowText::tabs`): a tab reaches the
//! next custom stop, lined up left, centered, right or on a decimal point, or
//! else the next default stop, and a leader fills the gap.
//!
//! Word's character looks are drawn here too (`FlowLook`): character
//! spacing and scale, no kerning where Word does not kern, its underline
//! kinds and colors, and copies of the letters for shadows, outlines and
//! embossing. Inline pictures and note marks are objects that take no bytes
//! of the text (`FlowObject`); bar tabs, a drop cap and right-to-left lines
//! are the paragraph's own.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowAlign {
    Left,
    Center,
    Right,
    Justify,
}

/// One styled run and the size it is shaped at.
#[derive(Clone, PartialEq)]
pub struct FlowRun {
    pub run: TextRun,
    pub size: Pixels,
    /// How far the baseline is raised (superscript, `w:position`); negative lowers it.
    pub rise: Pixels,
    /// The font's single line as a multiple of its size, as Word measures it;
    /// `None` uses the shaped ascent and descent.
    pub line_factor: Option<f32>,
    /// Word's looks beyond the text run's own.
    pub look: FlowLook,
}

impl FlowRun {
    pub fn new(run: TextRun, size: Pixels, rise: Pixels, line_factor: Option<f32>) -> Self {
        Self { run, size, rise, line_factor, look: FlowLook::default() }
    }
}

/// Word's character looks that a GPUI text run cannot carry.
#[derive(Clone, Debug, PartialEq)]
pub struct FlowLook {
    /// Space added after every character (`w:spacing`); negative condenses.
    pub spacing: Pixels,
    /// The characters' width as a fraction of normal (`w:w`). Narrower
    /// letters are drawn smaller; wider ones are spread apart, since a
    /// glyph cannot be stretched.
    pub scale: f32,
    /// Whether the font's letter pairs are kerned. Word kerns only a run
    /// with `w:kern` at or above its size.
    pub kern: bool,
    /// An underline the painter draws: Word's kinds and colors.
    pub underline: Option<FlowUnderline>,
    /// Copies of the letters drawn under them: shadows, outlines, embossing.
    pub copies: Vec<FlowCopy>,
}

impl Default for FlowLook {
    fn default() -> Self {
        Self { spacing: px(0.), scale: 1.0, kern: true, underline: None, copies: Vec::new() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowUnderline {
    pub stroke: FlowStroke,
    pub color: Hsla,
    /// Twice as thick: `thick` and the heavy kinds.
    pub heavy: bool,
    /// Two lines: `double` and `wavyDouble`.
    pub double: bool,
    /// Spaces are left without a line (`words`).
    pub words: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowStroke {
    Solid,
    Dotted,
    Dash,
    LongDash,
    DotDash,
    DotDotDash,
    Wavy,
}

/// A copy of a run's letters, `offset` from them, in `color`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowCopy {
    pub offset: Point<Pixels>,
    pub color: Hsla,
}

/// Something in a line that takes no bytes of the text.
#[derive(Clone, PartialEq)]
pub enum FlowObject {
    /// A box this wide and tall standing on the baseline before byte `at`:
    /// an inline picture, painted by the next of the text's elements.
    Box { at: usize, width: Pixels, height: Pixels },
    /// Text drawn before byte `at` that is not part of the paragraph's
    /// text: a footnote or endnote mark.
    Label { at: usize, text: SharedString, run: Box<FlowRun> },
}

impl FlowObject {
    fn at(&self) -> usize {
        match self {
            FlowObject::Box { at, .. } | FlowObject::Label { at, .. } => *at,
        }
    }
}

/// A drop cap: a letter as tall as the first few lines, which run beside it.
#[derive(Clone, PartialEq)]
pub struct FlowDrop {
    pub text: SharedString,
    pub runs: Vec<FlowRun>,
    /// How many lines it reaches down.
    pub lines: usize,
    /// The space between the letter and the text.
    pub gap: Pixels,
    /// In the margin left of the text, rather than inside the column.
    pub in_margin: bool,
}

/// Bar tabs: rules down the paragraph, from the text's left edge.
#[derive(Clone, Debug, PartialEq)]
struct FlowBars {
    xs: Vec<Pixels>,
    width: Pixels,
    color: Hsla,
}

/// A tab stop, from the left edge of the text column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowTab {
    pub x: Pixels,
    pub align: FlowTabAlign,
    /// Repeated across the tab's gap: '.', '-', '_' or '·'.
    pub leader: Option<char>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowTabAlign {
    Left,
    Center,
    Right,
    Decimal,
}

#[derive(Clone, Debug, PartialEq)]
struct FlowTabs {
    stops: Vec<FlowTab>,
    /// Default stops every this far, past the last custom stop.
    interval: Pixels,
    /// How far the paragraph's left indent sits from the column's edge.
    origin: Pixels,
}

/// How tall a line is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FlowLine {
    /// CSS: the size times a multiple (the Electron page view, RTF and ODT).
    Css(f32),
    /// Word's auto rule: the font's own single line times a multiple.
    Word(f32),
    /// Word's exact rule: every line this tall.
    Exact(Pixels),
    /// Word's at-least rule: the single line, but no shorter than this.
    AtLeast(Pixels),
}

impl FlowLine {
    fn height(self, size: Pixels, natural: Pixels) -> Pixels {
        match self {
            FlowLine::Css(multiple) => size * multiple,
            FlowLine::Word(multiple) => natural * multiple,
            FlowLine::Exact(height) => height,
            FlowLine::AtLeast(height) => natural.max(height),
        }
    }
}

struct Piece {
    start: usize,
    end: usize,
    x: Pixels,
    /// How much of the line it takes (more than its glyphs for a tab).
    width: Pixels,
    line: ShapedLine,
    /// The run's own CSS line height (size × multiple).
    line_height: Pixels,
    /// Top of this piece's line box, below the line's top; a box object's own top.
    top: Pixels,
    rise: Pixels,
    /// A tab's leader: its glyphs, how far in they start, and their top.
    leader: Option<(ShapedLine, Pixels, Pixels)>,
    /// The index of the object it draws, in `Spec::objects`.
    object: Option<usize>,
}

struct Line {
    top: Pixels,
    height: Pixels,
    /// The baseline, below the line's top.
    baseline: Pixels,
    start: usize,
    end: usize,
    /// Where an empty line draws its caret.
    empty_x: Pixels,
    /// What justification adds after each word.
    gap: Pixels,
    pieces: Vec<Piece>,
}

struct Laid {
    /// What these lines were built from.
    spec: Rc<Spec>,
    wrap: Option<Pixels>,
    lines: Vec<Line>,
    origin: Point<Pixels>,
    size: Size<Pixels>,
    text: SharedString,
    /// The drop cap's letter and where its line box's top left sits.
    drop: Option<(ShapedLine, Point<Pixels>, Pixels)>,
}

/// The layout of one painted paragraph, kept from the last frame for carets,
/// clicks and the input method.
#[derive(Clone, Default)]
pub struct FlowLayout(Rc<RefCell<Option<Laid>>>);

struct Token {
    start: usize,
    end: usize,
    line: ShapedLine,
    width: Pixels,
    /// Width without the trailing spaces, which never count against the wrap.
    fit: Pixels,
    breakable: bool,
    forced: bool,
    line_height: Pixels,
    rise: Pixels,
    /// Height above and below the baseline, as the line counts it.
    ascent: Pixels,
    descent: Pixels,
    /// Set on a tab when the paragraph has Word's stops.
    tab: Option<Tab>,
    /// The index of the object it is, in `Spec::objects`.
    object: Option<usize>,
}

/// What a tab needs to find its width once its line position is known.
struct Tab {
    /// Width of the text after it, up to the next tab or the line's end.
    after: Pixels,
    /// Width of that text up to its first decimal point.
    decimal: Option<Pixels>,
    style: TextRun,
    size: Pixels,
    leader: Option<char>,
}

#[derive(PartialEq)]
struct Spec {
    text: SharedString,
    runs: Vec<FlowRun>,
    align: FlowAlign,
    line: FlowLine,
    strut_factor: Option<f32>,
    /// The paragraph's own font and size: the strut every line is at least as tall as.
    strut: TextRun,
    strut_size: Pixels,
    /// Where the first line starts against the others: a first-line indent, or negative for a hanging one.
    first_line: Pixels,
    /// Word's tab stops; without them a tab is drawn as the font draws it.
    tabs: Option<FlowTabs>,
    /// Pictures and note marks, in text order.
    objects: Vec<FlowObject>,
    bars: Option<FlowBars>,
    drop: Option<FlowDrop>,
    /// A right-to-left paragraph: each line reads from the right.
    rtl: bool,
}

/// Right-to-left letters: Hebrew, Arabic, Syriac, Thaana, N'Ko and their presentation forms.
fn is_rtl(ch: char) -> bool {
    matches!(ch as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF)
}

/// Text whose glyphs can come back against byte order: right-to-left
/// letters, and the controls that run what follows them right to left (the
/// mark, embedding, override and isolate), Latin letters included.
fn runs_backward(ch: char) -> bool {
    is_rtl(ch) || matches!(ch, '\u{200F}' | '\u{202B}' | '\u{202E}' | '\u{2067}')
}

thread_local! {
    /// Glyph advances by font and character at 1000 px, for unkerned runs:
    /// an advance grows with the size, so one entry serves every zoom.
    static ADVANCES: RefCell<HashMap<(FontId, char), Option<f32>>> = RefCell::new(HashMap::new());
}

fn advance(system: &WindowTextSystem, font: FontId, size: Pixels, ch: char) -> Option<Pixels> {
    let per_1000 = ADVANCES.with(|cache| *cache.borrow_mut().entry((font, ch)).or_insert_with(|| system.advance(font, px(1000.), ch).ok().map(|s| f32::from(s.width))));
    per_1000.map(|w| size * (w / 1000.0))
}

/// Word's positions for a shaped piece of text: without kerning where Word
/// does not kern, then with its character spacing (`spacing`: bytes and the
/// space after each of their characters) and stretched by `stretch`.
fn finish(system: &WindowTextSystem, line: &mut ShapedLine, text: &str, spacing: &[(usize, Pixels)], stretch: f32, kern: bool) {
    let spaced = stretch != 1.0 || spacing.iter().any(|s| s.1 != px(0.));
    // Unkerned, each glyph starts where the advances before it end. Only
    // text of one glyph per character in order can be read that way.
    let mut plain: Option<Vec<Pixels>> = None;
    if !kern {
        let mut next = 0;
        let mut xs = Vec::new();
        let mut x = px(0.);
        'glyphs: for run in &line.runs {
            for g in &run.glyphs {
                let ch = text.get(g.index..).and_then(|t| t.chars().next());
                let step = ch.and_then(|ch| advance(system, run.font_id, line.font_size, ch));
                match (ch, step) {
                    (Some(ch), Some(step)) if !g.is_emoji && g.index == next => {
                        xs.push(x);
                        x += step;
                        next += ch.len_utf8();
                    }
                    _ => {
                        next = usize::MAX;
                        break 'glyphs;
                    }
                }
            }
        }
        if next == text.len() {
            xs.push(x);
            plain = Some(xs);
        }
    }
    if plain.is_none() && !spaced {
        return;
    }
    // The spacing before each byte: every character before it adds its run's.
    let mut add = vec![px(0.); text.len() + 1];
    let mut total = px(0.);
    let mut at = 0;
    for &(len, space) in spacing {
        let end = (at + len).min(text.len());
        for (i, ch) in text.get(at..end).unwrap_or_default().char_indices() {
            for slot in &mut add[at + i..at + i + ch.len_utf8()] {
                *slot = total;
            }
            total += space;
        }
        at = end;
    }
    for slot in &mut add[at..] {
        *slot = total;
    }
    let old: &LineLayout = line;
    let mut k = 0;
    let mut runs = Vec::with_capacity(old.runs.len());
    for run in &old.runs {
        let mut glyphs = Vec::with_capacity(run.glyphs.len());
        for g in &run.glyphs {
            let x = plain.as_ref().map_or(g.position.x, |xs| xs[k]);
            k += 1;
            glyphs.push(ShapedGlyph { position: point(x * stretch + add[g.index.min(text.len())], g.position.y), ..g.clone() });
        }
        runs.push(ShapedRun { font_id: run.font_id, glyphs });
    }
    let natural = plain.as_ref().and_then(|xs| xs.last().copied()).unwrap_or(old.width);
    let layout = LineLayout { font_size: old.font_size, width: natural * stretch + total, ascent: old.ascent, descent: old.descent, runs, len: old.len };
    **line = Arc::new(layout);
}

/// The runs of `runs` over bytes `from..to`, cut to fit.
fn slice_runs(runs: &[TextRun], from: usize, to: usize) -> Vec<TextRun> {
    let mut out = Vec::new();
    let mut at = 0;
    for r in runs {
        let (a, b) = (at.max(from), (at + r.len).min(to));
        if b > a {
            out.push(TextRun { len: b - a, ..r.clone() });
        }
        at += r.len;
    }
    out
}

fn slice_spacing(spacing: &[(usize, Pixels)], from: usize, to: usize) -> Vec<(usize, Pixels)> {
    let mut out = Vec::new();
    let mut at = 0;
    for &(len, space) in spacing {
        let (a, b) = (at.max(from), (at + len).min(to));
        if b > a {
            out.push((b - a, space));
        }
        at += len;
    }
    out
}

/// One shaping of runs of a size, baseline, scale and kerning, handed out a token at a time.
struct Group<'a> {
    system: &'a WindowTextSystem,
    text: SharedString,
    runs: Vec<TextRun>,
    spacing: Vec<(usize, Pixels)>,
    size: Pixels,
    stretch: f32,
    kern: bool,
    /// Right-to-left text is shaped a token at a time: a split of its
    /// shaping would cut glyphs that are not in byte order.
    alone: bool,
    rest: ShapedLine,
    from: usize,
}

impl Group<'_> {
    fn take(&mut self, to: usize) -> ShapedLine {
        let line = if self.alone {
            let runs = slice_runs(&self.runs, self.from, to);
            let piece = &self.text[self.from..to];
            let mut line = self.system.shape_line(SharedString::from(piece.to_string()), self.size, &runs, None);
            finish(self.system, &mut line, piece, &slice_spacing(&self.spacing, self.from, to), self.stretch, self.kern);
            line
        } else {
            let (head, tail) = self.rest.split_at(to - self.from);
            self.rest = tail;
            head
        };
        self.from = to;
        line
    }
}

fn tokens(spec: &Spec, window: &mut Window) -> Vec<Token> {
    let text = spec.text.as_ref();
    let system = window.text_system().clone();
    let mut out = Vec::new();
    let mut at = 0;
    let mut i = 0;
    while i < spec.runs.len() && at < text.len() {
        // Consecutive runs of one size, baseline, scale and kerning shape together.
        let first = &spec.runs[i];
        let (size, rise, factor, scale, kern) = (first.size, first.rise, first.line_factor, first.look.scale, first.look.kern);
        let mut runs = Vec::new();
        let mut spacing = Vec::new();
        let mut end = at;
        while i < spec.runs.len() && {
            let r = &spec.runs[i];
            r.size == size && r.rise == rise && r.line_factor == factor && r.look.scale == scale && r.look.kern == kern
        } {
            let len = spec.runs[i].run.len.min(text.len() - end);
            if len > 0 {
                runs.push(TextRun { len, ..spec.runs[i].run.clone() });
                spacing.push((len, spec.runs[i].look.spacing));
            }
            end += len;
            i += 1;
        }
        if end == at {
            continue;
        }
        let piece = &text[at..end];
        let tabbing = spec.tabs.is_some();
        // Newlines are forced breaks, and tabs with stops are sized later; both shape as a space of the same byte length.
        let shaped_text: SharedString = if piece.contains('\n') || (tabbing && piece.contains('\t')) {
            piece.replace('\n', " ").replace('\t', if tabbing { " " } else { "\t" }).into()
        } else {
            SharedString::from(piece.to_string())
        };
        // Narrower letters are shaped smaller; the line keeps the full size's height.
        let shrink = scale.clamp(0.01, 1.0);
        let shape_size = size * shrink;
        let mut whole = system.shape_line(shaped_text.clone(), shape_size, &runs, None);
        let alone = piece.chars().any(runs_backward);
        if !alone {
            finish(&system, &mut whole, &shaped_text, &spacing, scale.max(1.0), kern);
        }
        let (ascent, descent) = (whole.ascent / shrink, whole.descent / shrink);
        let natural = factor.map_or(ascent + descent, |f| size * f);
        let line_height = spec.line.height(size, natural);
        let mut group = Group { system: &system, text: shaped_text, runs, spacing, size: shape_size, stretch: scale.max(1.0), kern, alone, rest: whole, from: 0 };
        let token = |start: usize, end: usize, line: ShapedLine, width: Pixels, fit: Pixels, breakable: bool, forced: bool, tab: Option<Tab>| Token {
            start,
            end,
            line,
            width,
            fit,
            breakable,
            forced,
            line_height,
            rise,
            ascent,
            descent,
            tab,
            object: None,
        };
        let mut from = 0;
        let mut j = 0;
        while j < piece.len() {
            let ch = piece[j..].chars().next().unwrap_or(' ');
            let tab = tabbing && ch == '\t';
            // An object sits between tokens.
            let object = spec.objects.iter().any(|o| o.at() == at + j);
            if (tab || object) && j > from {
                // The text before a tab is a token of its own.
                let head = group.take(j);
                let width = head.width();
                out.push(token(at + from, at + j, head, width, width, false, false, None));
                from = j;
            }
            j += ch.len_utf8();
            let forced = ch == '\n';
            let breakable = tab || forced || (ch.is_whitespace() && piece[j..].chars().next().is_none_or(|next| !next.is_whitespace() || next == '\n'));
            let object_next = spec.objects.iter().any(|o| o.at() == at + j);
            if !(breakable || object_next || j >= piece.len()) {
                continue;
            }
            let head = group.take(j);
            let token_text = &piece[from..j];
            let trimmed = token_text.trim_end().len();
            let width = head.width();
            let fit = if group.alone && token_text.chars().any(runs_backward) {
                // CoreText hangs a right-to-left word's trailing spaces left
                // of x = 0, so the word's end is its width less their advances.
                let font = head.runs.iter().find(|r| r.glyphs.iter().any(|g| g.index >= trimmed)).or(head.runs.last()).map(|r| r.font_id);
                let spaces = font.map_or(px(0.), |f| token_text[trimmed..].chars().filter_map(|c| advance(&system, f, shape_size, c)).fold(px(0.), |a, b| a + b));
                (width - spaces).max(px(0.))
            } else {
                head.x_for_index(trimmed)
            };
            let tab = tab.then(|| {
                // The run the tab belongs to styles its leader.
                let mut covered = 0;
                let style = group.runs.iter().find(|r| {
                    covered += r.len;
                    covered > from
                });
                Tab { after: px(0.), decimal: None, style: style.or(group.runs.last()).cloned().unwrap_or_else(|| spec.strut.clone()), size, leader: None }
            });
            out.push(token(at + from, at + j, head, width, fit, breakable || ch.is_whitespace(), forced, tab));
            from = j;
        }
        at = end;
    }
    if !spec.objects.is_empty() {
        out = with_objects(spec, out, &system);
    }
    // What follows each tab, for right, centered and decimal stops.
    for i in 0..out.len() {
        if out[i].tab.is_none() {
            continue;
        }
        let (mut after, mut decimal) = (px(0.), None);
        let mut k = i + 1;
        while k < out.len() && out[k].tab.is_none() {
            let t = &out[k];
            let last = t.forced || out.get(k + 1).is_none_or(|n| n.tab.is_some());
            if decimal.is_none()
                && let Some(dot) = text[t.start..t.end].find('.')
            {
                decimal = Some(after + t.line.x_for_index(dot));
            }
            after += if last { t.fit } else { t.width };
            if t.forced {
                break;
            }
            k += 1;
        }
        if let Some(tab) = out[i].tab.as_mut() {
            tab.after = after;
            tab.decimal = decimal;
        }
    }
    out
}

/// The text's tokens with its objects among them, each before the token at its byte.
fn with_objects(spec: &Spec, text: Vec<Token>, system: &Rc<WindowTextSystem>) -> Vec<Token> {
    let end = spec.text.len();
    let mut objects: Vec<Token> = spec
        .objects
        .iter()
        .enumerate()
        .map(|(index, object)| match object {
            FlowObject::Box { at, width, height } => {
                let line = system.shape_line(SharedString::default(), px(1.), &[], None);
                let line_height = match spec.line {
                    FlowLine::Exact(h) => h,
                    _ => *height,
                };
                let at = (*at).min(end);
                Token { start: at, end: at, line, width: *width, fit: *width, breakable: false, forced: false, line_height, rise: px(0.), ascent: *height, descent: px(0.), tab: None, object: Some(index) }
            }
            FlowObject::Label { at, text, run } => {
                let label = text.replace(['\n', '\t'], " ");
                let line = system.shape_line(label.clone().into(), run.size, &[TextRun { len: label.len(), ..run.run.clone() }], None);
                let natural = run.line_factor.map_or(line.ascent + line.descent, |f| run.size * f);
                let line_height = spec.line.height(run.size, natural);
                let width = line.width();
                let at = (*at).min(end);
                let (ascent, descent) = (line.ascent, line.descent);
                Token { start: at, end: at, line, width, fit: width, breakable: false, forced: false, line_height, rise: run.rise, ascent, descent, tab: None, object: Some(index) }
            }
        })
        .collect();
    objects.sort_by_key(|t| t.start);
    let mut merged = Vec::with_capacity(text.len() + objects.len());
    let mut objects = objects.into_iter().peekable();
    for token in text {
        while objects.peek().is_some_and(|o| o.start <= token.start) {
            merged.extend(objects.next());
        }
        merged.push(token);
    }
    merged.extend(objects);
    merged
}

/// How wide a tab at `at` (from the left indent) is, its leader, and, for a
/// right, centered or decimal stop, where the stop is: Word keeps the text
/// that lines up on such a stop on its line, even past the right margin.
fn tab_advance(tabs: &FlowTabs, tab: &Tab, at: Pixels, hanging: bool) -> (Pixels, Option<char>, Option<Pixels>) {
    let column = at + tabs.origin;
    let slack = px(0.5);
    let custom = tabs.stops.iter().find(|s| s.x > column + slack).copied();
    // A hanging indent's edge is a stop for the first line.
    let hang = (hanging && at < -slack).then_some(FlowTab { x: tabs.origin, align: FlowTabAlign::Left, leader: None });
    let stop = match (custom, hang) {
        (Some(c), Some(h)) => {
            if h.x < c.x {
                h
            } else {
                c
            }
        }
        (c, h) => c.or(h).unwrap_or_else(|| {
            let interval = tabs.interval.max(px(1.));
            FlowTab { x: interval * (((column + slack) / interval).floor() + 1.0), align: FlowTabAlign::Left, leader: None }
        }),
    };
    let target = match stop.align {
        FlowTabAlign::Left => stop.x,
        FlowTabAlign::Center => stop.x - tab.after / 2.0,
        FlowTabAlign::Right => stop.x - tab.after,
        FlowTabAlign::Decimal => stop.x - tab.decimal.unwrap_or(tab.after),
    };
    let aligned = (stop.align != FlowTabAlign::Left).then_some(stop.x);
    ((target - column).max(px(0.)), stop.leader, aligned)
}

fn split_token(token: Token, room: Pixels, text: &str) -> (Token, Token) {
    let local = &text[token.start..token.end];
    let mut cut = token.line.closest_index_for_x(room).min(local.len());
    while cut > 0 && (!local.is_char_boundary(cut) || token.line.x_for_index(cut) > room) {
        cut -= 1;
    }
    if cut == 0 {
        cut = local.chars().next().map_or(local.len(), char::len_utf8);
    }
    let (head, tail) = token.line.split_at(cut);
    let head_width = head.width();
    let tail_width = tail.width();
    let tail_fit = (token.fit - head_width).max(px(0.));
    (
        Token {
            start: token.start,
            end: token.start + cut,
            width: head_width,
            fit: head_width,
            line: head,
            breakable: false,
            forced: false,
            line_height: token.line_height,
            rise: token.rise,
            ascent: token.ascent,
            descent: token.descent,
            tab: None,
            object: None,
        },
        Token { start: token.start + cut, end: token.end, width: tail_width, fit: tail_fit, line: tail, ..token },
    )
}

/// The spaces a token ends with, as wide as they are drawn; none for a tab.
fn trailing_space(t: &Token) -> Pixels {
    if t.tab.is_some() { px(0.) } else { (t.width - t.fit).max(px(0.)) }
}

/// The order a right-to-left line shows its tokens in, from the left: runs
/// of right-to-left tokens read from the right, and a run of left-to-right
/// ones (with the neutral tokens between them) keeps its own order.
///
/// Also how far right each token's letters are drawn in its slot. A slot is
/// as wide as its token with the trailing spaces, and the letters are drawn
/// from the slot's left, so the gap is on the right. In a right-to-left line
/// the gap belongs on the left, toward the next word: a right-to-left token
/// is drawn past its own spaces, and a left-to-right run past its last
/// token's.
fn visual_order(row: &[Token], text: &str) -> (Vec<usize>, Vec<Pixels>) {
    let class = |t: &Token| -> Option<bool> {
        if t.object.is_some() {
            return None;
        }
        text[t.start..t.end].chars().find_map(|c| if is_rtl(c) { Some(true) } else if c.is_alphabetic() { Some(false) } else { None })
    };
    let classes: Vec<Option<bool>> = row.iter().map(class).collect();
    let ltr: Vec<bool> = (0..row.len())
        .map(|i| match classes[i] {
            Some(rtl) => !rtl,
            None => classes[..i].iter().rev().find_map(|c| *c) == Some(false) && classes[i + 1..].iter().find_map(|c| *c) == Some(false),
        })
        .collect();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < row.len() {
        let mut j = i;
        while j < row.len() && ltr[j] == ltr[i] {
            j += 1;
        }
        spans.push((i, j, ltr[i]));
        i = j;
    }
    let mut order = Vec::with_capacity(row.len());
    let mut shifts = vec![px(0.); row.len()];
    for &(a, b, ltr) in spans.iter().rev() {
        if ltr {
            shifts[a..b].fill(trailing_space(&row[b - 1]));
            order.extend(a..b);
        } else {
            for (k, t) in row.iter().enumerate().take(b).skip(a) {
                shifts[k] = trailing_space(t);
            }
            order.extend((a..b).rev());
        }
    }
    (order, shifts)
}

fn build(spec: &Rc<Spec>, wrap: Option<Pixels>, window: &mut Window) -> Laid {
    let text = spec.text.as_ref();
    let system = window.text_system().clone();
    let strut = system.shape_line(" ".into(), spec.strut_size, &[TextRun { len: 1, ..spec.strut.clone() }], None);
    let strut_natural = spec.strut_factor.map_or(strut.ascent + strut.descent, |f| spec.strut_size * f);
    let strut_height = spec.line.height(spec.strut_size, strut_natural);
    let strut_half = (strut_height - (strut.ascent + strut.descent)) / 2.0;
    let (strut_above, strut_below) = (strut_half + strut.ascent, strut_half + strut.descent);

    // A drop cap's letter, and how far the lines beside it move in.
    let letter = spec.drop.as_ref().filter(|d| !d.text.is_empty() && !d.runs.is_empty()).map(|d| {
        let size = d.runs.iter().map(|r| r.size).fold(px(0.), Pixels::max);
        let label = d.text.replace(['\n', '\t'], " ");
        let mut runs = Vec::new();
        let mut covered = 0;
        for r in &d.runs {
            let len = r.run.len.min(label.len() - covered);
            if len > 0 {
                runs.push(TextRun { len, ..r.run.clone() });
            }
            covered += len;
        }
        (system.shape_line(label.into(), size, &runs, None), d.lines.max(1), d.gap, d.in_margin)
    });
    let drop_lines = letter.as_ref().map_or(0, |l| l.1);
    let drop_indent = letter.as_ref().map_or(px(0.), |(line, _, gap, margin)| if *margin { px(0.) } else { line.width() + *gap });
    let beside = |row: usize| if row < drop_lines { drop_indent } else { px(0.) };

    // Group tokens into lines.
    let mut rows: Vec<(Vec<Token>, bool)> = Vec::new();
    let mut row: Vec<Token> = Vec::new();
    let mut x = px(0.);
    let mut pending: Vec<Token> = Vec::new();
    let mut all = tokens(spec, window).into_iter().peekable();
    let full = wrap.unwrap_or(px(f32::MAX));
    // The first line is narrower by a first-line indent and wider by a hanging one; lines beside a drop cap are narrower.
    let line_limit = |rows: &Vec<(Vec<Token>, bool)>| (if rows.is_empty() { full - spec.first_line } else { full }) - beside(rows.len());
    // How far this line's right, centered and decimal stops let its text go.
    let mut reach = px(0.);
    // A picture in the line: Word breaks a line on either side of one.
    let boxed = |t: &Token| t.object.is_some_and(|i| matches!(spec.objects.get(i), Some(FlowObject::Box { .. })));
    loop {
        let limit = line_limit(&rows).max(reach);
        // One unbreakable group: tokens up to and including a break point.
        pending.clear();
        while let Some(token) = all.next_if(|t| pending.is_empty() || !boxed(t)) {
            let stop = token.breakable || token.forced || boxed(&token);
            pending.push(token);
            if stop {
                break;
            }
        }
        if pending.is_empty() {
            break;
        }
        let group_fit = pending.iter().rev().skip(1).map(|t| t.width).fold(px(0.), |a, b| a + b) + pending.last().map_or(px(0.), |t| t.fit);
        // Text after a right stop at the margin ends exactly on the limit; rounding must not wrap it.
        let slack = if row.iter().any(|t| t.tab.is_some()) { px(1.) } else { px(0.) };
        if !row.is_empty() && x + group_fit > limit + slack {
            rows.push((std::mem::take(&mut row), false));
            x = px(0.);
            reach = px(0.);
        }
        for mut token in pending.drain(..) {
            if let (Some(tabs), Some(tab)) = (&spec.tabs, token.tab.as_mut()) {
                let first = rows.is_empty();
                let shift = if first { spec.first_line } else { px(0.) } + beside(rows.len());
                let (width, leader, aligned) = tab_advance(tabs, tab, x + shift, first && spec.first_line < px(0.));
                token.width = width;
                tab.leader = leader;
                if let Some(stop) = aligned {
                    reach = reach.max(stop - tabs.origin - shift);
                }
            }
            // A picture wider than its line is drawn as wide as the line, its
            // shape kept, as Electron's are.
            let room = line_limit(&rows);
            if boxed(&token) && token.width > room && room > px(0.) {
                let scale = room / token.width;
                token.width = room;
                token.fit = room;
                token.ascent = token.ascent * scale;
                if !matches!(spec.line, FlowLine::Exact(_)) {
                    token.line_height = token.ascent;
                }
            }
            // A word wider than the line is cut across lines, except one
            // whose glyphs run backward (right-to-left letters, or Latin in a
            // right-to-left control): they are not in byte order, and GPUI's
            // split assumes they are (it overflowed and panicked). That word
            // runs past the line's end instead.
            while x + token.fit > line_limit(&rows).max(reach) + slack
                && token.end - token.start > 1
                && !text[token.start..token.end].chars().any(runs_backward)
                && token.line.x_for_index(1) < token.fit
            {
                let room = line_limit(&rows).max(reach) - x;
                if room <= px(0.) && !row.is_empty() {
                    rows.push((std::mem::take(&mut row), false));
                    x = px(0.);
                    reach = px(0.);
                    continue;
                }
                let (head, tail) = split_token(token, room.max(px(0.)), text);
                row.push(head);
                rows.push((std::mem::take(&mut row), false));
                x = px(0.);
                reach = px(0.);
                token = tail;
            }
            x += token.width;
            let forced = token.forced;
            row.push(token);
            if forced {
                rows.push((std::mem::take(&mut row), true));
                x = px(0.);
                reach = px(0.);
            }
        }
    }
    let trailing_break = rows.last().is_some_and(|(_, forced)| *forced);
    if !row.is_empty() || rows.is_empty() || trailing_break {
        rows.push((row, true));
    }
    if let Some(last) = rows.last_mut() {
        last.1 = true;
    }

    let width = wrap.unwrap_or_else(|| rows.iter().map(|(r, _)| r.iter().map(|t| t.width).fold(px(0.), |a, b| a + b)).fold(px(0.), Pixels::max));
    let mut lines = Vec::new();
    let mut top = px(0.);
    let mut cursor = 0;
    for (number, (row, last)) in rows.into_iter().enumerate() {
        let indent = if number == 0 { spec.first_line } else { px(0.) } + beside(number);
        let mut above = strut_above;
        let mut below = strut_below;
        for t in &row {
            let half = (t.line_height - (t.ascent + t.descent)) / 2.0;
            above = above.max(half + t.ascent);
            below = below.max(half + t.descent);
        }
        let content = row.iter().rev().skip(1).map(|t| t.width).fold(px(0.), |a, b| a + b) + row.last().map_or(px(0.), |t| t.fit);
        let free = (width - indent - content).max(px(0.));
        let (x, gap) = match spec.align {
            FlowAlign::Left => (px(0.), px(0.)),
            FlowAlign::Center => (free / 2.0, px(0.)),
            FlowAlign::Right => (free, px(0.)),
            FlowAlign::Justify => {
                let gaps = row.iter().rev().skip(1).filter(|t| t.breakable).count();
                // Word stretches no line that has a tab in it.
                if last || gaps == 0 || row.iter().any(|t| t.tab.is_some()) {
                    // A right-to-left paragraph's last line sits at its right edge.
                    (if spec.rtl { free } else { px(0.) }, px(0.))
                } else {
                    (px(0.), free / gaps as f32)
                }
            }
        };
        let mut x = x + indent;
        let start = row.first().map_or(cursor, |t| t.start);
        let end = row.last().map_or(cursor, |t| t.end);
        let empty_x = x;
        let count = row.len();
        // A right-to-left line shows its tokens from the right; the spaces
        // after its last word fall at its left end, past the text. The last
        // token is always in the leftmost run.
        let (order, shifts) = if spec.rtl { visual_order(&row, text) } else { ((0..count).collect(), vec![px(0.); count]) };
        if spec.rtl
            && let Some(last_token) = row.last()
        {
            x -= trailing_space(last_token);
        }
        let mut slots: Vec<Option<Token>> = row.into_iter().map(Some).collect();
        let mut pieces = Vec::with_capacity(count);
        for (n, &k) in order.iter().enumerate() {
            let Some(t) = slots[k].take() else { continue };
            let half = (t.line_height - (t.line.ascent + t.line.descent)) / 2.0;
            let leader = t.tab.as_ref().and_then(|tab| leader_glyphs(&system, tab, t.width, t.line_height, above));
            let boxed = t.object.is_some() && t.end == t.start && t.line.len() == 0;
            let piece_top = if boxed { above - t.ascent } else { above - (half + t.line.ascent) };
            let breakable = t.breakable;
            pieces.push(Piece { start: t.start, end: t.end, x: x + shifts[k], width: t.width, top: piece_top, line_height: t.line_height, rise: t.rise, line: t.line, leader, object: t.object });
            x += t.width;
            if n + 1 < count && breakable {
                x += gap;
            }
        }
        let height = above + below;
        lines.push(Line { top, height, baseline: above, start, end, empty_x, gap, pieces });
        top += height;
        cursor = end;
    }
    // The letter's baseline is the last line's beside it; a paragraph
    // shorter than the letter is as tall as it.
    let mut drop = None;
    if let Some((letter, deep, gap, in_margin)) = letter
        && let Some(last) = lines.last()
    {
        let (base, step) = match lines.get(deep - 1) {
            Some(line) => (line.top + line.baseline, px(0.)),
            None => (last.top + last.baseline, last.height * (deep - lines.len()) as f32),
        };
        let baseline = base + step;
        let x = if in_margin { -(letter.width() + gap) } else { px(0.) };
        let line_height = letter.ascent + letter.descent;
        top = top.max(baseline + letter.descent);
        let at = point(x, baseline - letter.ascent);
        drop = Some((letter, at, line_height));
    }
    Laid { spec: spec.clone(), wrap, lines, origin: Point::default(), size: size(width, top), text: spec.text.clone(), drop }
}

/// A tab's leader: as many of its glyphs as fit, ending at the stop.
fn leader_glyphs(system: &Rc<WindowTextSystem>, tab: &Tab, width: Pixels, line_height: Pixels, above: Pixels) -> Option<(ShapedLine, Pixels, Pixels)> {
    let glyph = tab.leader?;
    let style = TextRun { len: glyph.len_utf8(), background_color: None, underline: None, strikethrough: None, ..tab.style.clone() };
    let unit = system.shape_line(glyph.to_string().into(), tab.size, std::slice::from_ref(&style), None).width();
    if unit <= px(0.) {
        return None;
    }
    let count = ((width - unit * 0.5) / unit).floor().max(0.0) as usize;
    if count == 0 {
        return None;
    }
    let line = system.shape_line(glyph.to_string().repeat(count).into(), tab.size, &[TextRun { len: glyph.len_utf8() * count, ..style }], None);
    let half = (line_height - (line.ascent + line.descent)) / 2.0;
    let top = above - (half + line.ascent);
    Some((line, width - unit * count as f32, top))
}

impl FlowLayout {
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.0.borrow().as_ref().map_or_else(Bounds::default, |l| Bounds::new(l.origin, l.size))
    }

    /// Where the caret before byte `index` is drawn, and how tall it is.
    pub fn caret(&self, index: usize) -> (Point<Pixels>, Pixels) {
        let laid = self.0.borrow();
        let Some(laid) = laid.as_ref() else { return (Point::default(), px(16.)) };
        let Some(line) = line_for(laid, index) else { return (laid.origin, px(16.)) };
        let x = match line.pieces.iter().find(|p| index >= p.start && index < p.end).or_else(|| line.pieces.last().filter(|p| index >= p.end)) {
            // After an object, past it.
            Some(p) if p.start == p.end => p.x + p.width,
            Some(p) => p.x + p.line.x_for_index(index.min(p.end) - p.start),
            None => line.pieces.iter().find(|p| index <= p.start).map_or(line.empty_x, |p| p.x),
        };
        (point(laid.origin.x + x, laid.origin.y + line.top), line.height)
    }

    /// Where each glyph is drawn: its byte in the text and its window x.
    #[cfg(test)]
    pub(crate) fn glyph_xs(&self) -> Vec<(usize, Pixels)> {
        let laid = self.0.borrow();
        let Some(laid) = laid.as_ref() else { return Vec::new() };
        let mut out = Vec::new();
        for p in laid.lines.iter().flat_map(|l| l.pieces.iter()) {
            for g in p.line.runs.iter().flat_map(|r| r.glyphs.iter()) {
                out.push((p.start + g.index, laid.origin.x + p.x + g.position.x));
            }
        }
        out
    }

    /// Window rectangles covering bytes `range`, one per line it spans: what
    /// iOS draws its selection highlight and handles from.
    pub fn selection_rects(&self, range: std::ops::Range<usize>) -> Vec<Bounds<Pixels>> {
        let laid = self.0.borrow();
        let Some(laid) = laid.as_ref() else { return Vec::new() };
        let x_in = |line: &Line, index: usize| match line.pieces.iter().find(|p| index >= p.start && index < p.end).or_else(|| line.pieces.last().filter(|p| index >= p.end)) {
            // After an object (a picture or a note mark), past it.
            Some(p) if p.start == p.end => p.x + p.width,
            Some(p) => p.x + p.line.x_for_index(index.min(p.end) - p.start),
            None => line.pieces.iter().find(|p| index <= p.start).map_or(line.empty_x, |p| p.x),
        };
        let mut out = Vec::new();
        for line in &laid.lines {
            let a = range.start.max(line.start);
            let b = range.end.min(line.end);
            if a >= b {
                continue;
            }
            let (x0, x1) = (x_in(line, a), x_in(line, b));
            if x1 > x0 {
                out.push(Bounds::new(point(laid.origin.x + x0, laid.origin.y + line.top), size(x1 - x0, line.height)));
            }
        }
        out
    }

    /// Where each box object is drawn, in the window.
    #[cfg(test)]
    pub(crate) fn box_bounds(&self) -> Vec<Option<Bounds<Pixels>>> {
        let laid = self.0.borrow();
        let Some(laid) = laid.as_ref() else { return Vec::new() };
        box_places(laid).into_iter().map(|b| b.map(|b| Bounds::new(laid.origin + b.origin, b.size))).collect()
    }

    /// Where each underline stroke is drawn: its window x from and to.
    #[cfg(test)]
    pub(crate) fn underlines(&self) -> Vec<(Pixels, Pixels)> {
        self.0.borrow().as_ref().map_or_else(Vec::new, |laid| underline_strokes(laid).iter().map(|o| (o.from, o.to)).collect())
    }

    /// The byte index nearest a window point.
    pub fn index_at(&self, position: Point<Pixels>) -> usize {
        let laid = self.0.borrow();
        let Some(laid) = laid.as_ref() else { return 0 };
        let y = position.y - laid.origin.y;
        let Some(number) = laid.lines.iter().position(|l| y < l.top + l.height).or(laid.lines.len().checked_sub(1)) else { return 0 };
        let line = &laid.lines[number];
        let last = number + 1 == laid.lines.len();
        let x = position.x - laid.origin.x;
        let Some(first) = line.pieces.first() else { return line.start };
        if x <= first.x {
            return line.start;
        }
        for p in &line.pieces {
            if x < p.x + p.line.width() {
                return p.start + p.line.closest_index_for_x(x - p.x).min(p.end - p.start);
            }
        }
        line_end(laid, line, last)
    }

    /// The number of the line the caret before byte `index` is on, and how
    /// many lines there are, as last laid out.
    pub fn line_of(&self, index: usize) -> Option<(usize, usize)> {
        let laid = self.0.borrow();
        let laid = laid.as_ref()?;
        let line = line_for(laid, index)?;
        let number = laid.lines.iter().position(|l| std::ptr::eq(l, line))?;
        Some((number, laid.lines.len()))
    }

    /// The window y of line `number`'s middle, as last laid out.
    pub fn line_middle(&self, number: usize) -> Option<Pixels> {
        let laid = self.0.borrow();
        let laid = laid.as_ref()?;
        let line = laid.lines.get(number)?;
        Some(laid.origin.y + line.top + line.height / 2.0)
    }

    /// Each line's bottom in window coordinates, as last laid out: where
    /// Page view may break the paragraph across pages.
    pub fn line_bottoms(&self) -> Vec<Pixels> {
        self.0.borrow().as_ref().map_or_else(Vec::new, |l| l.lines.iter().map(|line| l.origin.y + line.top + line.height).collect())
    }

    /// The start or end of the visual line holding byte `index`.
    pub fn line_edge(&self, index: usize, end: bool) -> usize {
        let laid = self.0.borrow();
        let Some(laid) = laid.as_ref() else { return index };
        let Some(number) = laid.lines.iter().position(|l| index >= l.start && (index < l.end || l.start == l.end)).or(laid.lines.len().checked_sub(1)) else {
            return index;
        };
        let line = &laid.lines[number];
        if end { line_end(laid, line, number + 1 == laid.lines.len()) } else { line.start }
    }
}

/// The last caret position on a line: before its trailing space when the
/// text wraps, so the caret stays on that line.
fn line_end(laid: &Laid, line: &Line, last: bool) -> usize {
    if last {
        return line.end;
    }
    let text = laid.text.as_ref();
    let mut end = line.end;
    while end > line.start && text[..end].ends_with(|c: char| c.is_whitespace() && c != '\n') {
        end -= text[..end].chars().next_back().map_or(1, char::len_utf8);
    }
    if text[..line.end].ends_with('\n') { line.end - 1 } else { end }
}

fn line_for(laid: &Laid, index: usize) -> Option<&Line> {
    laid.lines
        .iter()
        .find(|l| index >= l.start && index < l.end)
        .or_else(|| laid.lines.iter().rev().find(|l| index >= l.start))
        .or(laid.lines.first())
}

/// Where each box object is drawn, from the text's top left, and how big: a
/// picture wider than its line was made as wide as the line.
fn box_places(laid: &Laid) -> Vec<Option<Bounds<Pixels>>> {
    let mut boxes = Vec::new();
    for (index, object) in laid.spec.objects.iter().enumerate() {
        if let FlowObject::Box { width, height, .. } = object {
            let place = laid.lines.iter().find_map(|line| {
                line.pieces.iter().find(|p| p.object == Some(index)).map(|p| {
                    let scale = if *width > px(0.) { p.width / *width } else { 1.0 };
                    Bounds::new(point(p.x, line.top + p.top - p.rise), size(p.width, *height * scale))
                })
            });
            boxes.push(place);
        }
    }
    boxes
}

/// The element. Build one per frame; its `layout()` handle answers caret and
/// click questions about what was painted.
pub struct FlowText {
    spec: Rc<Spec>,
    layout: FlowLayout,
    /// What paints each box object, in order.
    elements: Vec<AnyElement>,
    /// The drop cap's own paragraph, drawn in the letter's place.
    letter: Option<(AnyElement, FlowLayout)>,
}

impl FlowText {
    pub fn new(text: impl Into<SharedString>, runs: Vec<FlowRun>, align: FlowAlign, multiple: f32, strut: TextRun, strut_size: Pixels) -> Self {
        let spec = Spec {
            text: text.into(),
            runs,
            align,
            line: FlowLine::Css(multiple),
            strut_factor: None,
            strut,
            strut_size,
            first_line: px(0.),
            tabs: None,
            objects: Vec::new(),
            bars: None,
            drop: None,
            rtl: false,
        };
        Self { spec: Rc::new(spec), layout: FlowLayout::default(), elements: Vec::new(), letter: None }
    }

    /// Pictures and note marks in the lines; `elements` paint the box objects, in order.
    pub fn objects(mut self, objects: Vec<FlowObject>, elements: Vec<AnyElement>) -> Self {
        if let Some(spec) = Rc::get_mut(&mut self.spec) {
            spec.objects = objects;
        }
        self.elements = elements;
        self
    }

    /// Bar tabs: rules `width` wide down the paragraph, at `xs` from the text's left edge.
    pub fn bars(mut self, xs: Vec<Pixels>, width: Pixels, color: Hsla) -> Self {
        if let Some(spec) = Rc::get_mut(&mut self.spec)
            && !xs.is_empty()
        {
            spec.bars = Some(FlowBars { xs, width, color });
        }
        self
    }

    /// A drop cap the first lines run beside.
    pub fn drop_cap(mut self, drop: FlowDrop) -> Self {
        if let Some(spec) = Rc::get_mut(&mut self.spec) {
            spec.drop = Some(drop);
        }
        self
    }

    /// The drop cap's own paragraph, laid out on its own and drawn where the
    /// letter goes, its baseline on the letter's: its caret, selection and
    /// marked text then show. Without it the letter is painted alone.
    pub fn drop_text(mut self, text: FlowText) -> Self {
        let layout = text.layout().clone();
        self.letter = Some((text.into_any_element(), layout));
        self
    }

    /// Lines that read from the right.
    pub fn right_to_left(mut self, rtl: bool) -> Self {
        if let Some(spec) = Rc::get_mut(&mut self.spec) {
            spec.rtl = rtl;
        }
        self
    }

    /// The font and size every line is at least as tall as.
    pub fn strut(mut self, strut: TextRun, size: Pixels) -> Self {
        if let Some(spec) = Rc::get_mut(&mut self.spec) {
            spec.strut = strut;
            spec.strut_size = size;
        }
        self
    }

    /// Lay lines out by a Word line rule; the strut's single line is `strut_factor` times its size.
    pub fn line(mut self, line: FlowLine, strut_factor: Option<f32>) -> Self {
        if let Some(spec) = Rc::get_mut(&mut self.spec) {
            spec.line = line;
            spec.strut_factor = strut_factor;
        }
        self
    }

    /// Start the first line further in (positive) or further out (negative, a hanging indent).
    pub fn first_line(mut self, offset: Pixels) -> Self {
        if let Some(spec) = Rc::get_mut(&mut self.spec) {
            spec.first_line = offset;
        }
        self
    }

    /// Use Word's tab stops. `origin` is how far the left indent sits from
    /// the text column's edge, which stops are measured from; `interval`
    /// spaces the default stops.
    pub fn tabs(mut self, stops: Vec<FlowTab>, interval: Pixels, origin: Pixels) -> Self {
        if let Some(spec) = Rc::get_mut(&mut self.spec) {
            spec.tabs = Some(FlowTabs { stops, interval, origin });
        }
        self
    }

    pub fn layout(&self) -> &FlowLayout {
        &self.layout
    }

    /// Take over `previous`, the layout this paragraph had last frame, when
    /// it was built from the same text, runs and look: its lines are reused
    /// as long as the width is the same too.
    pub fn keep(mut self, previous: Option<&FlowLayout>) -> Self {
        if let Some(previous) = previous
            && previous.0.borrow().as_ref().is_some_and(|laid| Rc::ptr_eq(&laid.spec, &self.spec) || *laid.spec == *self.spec)
        {
            self.layout = previous.clone();
        }
        self
    }
}

impl IntoElement for FlowText {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for FlowText {
    type RequestLayoutState = ();
    /// Whether the drop cap's own paragraph was placed, and is painted for the letter.
    type PrepaintState = bool;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, ()) {
        let spec = self.spec.clone();
        let state = self.layout.clone();
        let id = window.request_measured_layout(Default::default(), move |known, available, window, _| {
            let wrap = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            if let Some(laid) = state.0.borrow().as_ref()
                && laid.wrap == wrap
            {
                return laid.size;
            }
            let laid = build(&spec, wrap, window);
            let size = laid.size;
            *state.0.borrow_mut() = Some(laid);
            size
        });
        (id, ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> bool {
        let stale = self.layout.0.borrow().as_ref().is_none_or(|l| l.wrap != Some(bounds.size.width));
        if stale {
            *self.layout.0.borrow_mut() = Some(build(&self.spec, Some(bounds.size.width), window));
        }
        if let Some(laid) = self.layout.0.borrow_mut().as_mut() {
            laid.origin = bounds.origin;
        }
        // The drop cap's paragraph, its first baseline on the letter's.
        let place = self.layout.0.borrow().as_ref().and_then(|l| l.drop.as_ref().map(|(letter, at, _)| (l.origin + *at, letter.ascent)));
        let mut placed = false;
        if let (Some((element, text)), Some((at, ascent))) = (self.letter.as_mut(), place) {
            element.layout_as_root(size(AvailableSpace::MaxContent, AvailableSpace::MaxContent), window, cx);
            let baseline = text.0.borrow().as_ref().and_then(|l| l.lines.first().map(|line| line.top + line.baseline)).unwrap_or(ascent);
            element.prepaint_at(point(at.x, at.y + ascent - baseline), window, cx);
            placed = true;
        }
        if self.elements.is_empty() {
            return placed;
        }
        // Each box object's element, laid out at the box's size and place.
        let laid = self.layout.0.borrow();
        let Some(laid) = laid.as_ref() else { return placed };
        for (element, place) in self.elements.iter_mut().zip(box_places(laid)) {
            let Some(place) = place else { continue };
            element.layout_as_root(place.size.map(AvailableSpace::Definite), window, cx);
            element.prepaint_at(laid.origin + place.origin, window, cx);
        }
        placed
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), placed: &mut bool, window: &mut Window, cx: &mut App) {
        {
            let laid = self.layout.0.borrow();
            let Some(laid) = laid.as_ref() else { return };
            let spec = &laid.spec;
            if let Some(bars) = &spec.bars {
                for x in &bars.xs {
                    window.paint_quad(fill(Bounds::new(point(laid.origin.x + *x - bars.width / 2.0, laid.origin.y), size(bars.width, laid.size.height)), bars.color));
                }
            }
            let copies = spec.runs.iter().any(|r| !r.look.copies.is_empty());
            for pass in [Pass::Background, Pass::Copies, Pass::Text] {
                if pass == Pass::Copies && !copies {
                    continue;
                }
                for line in &laid.lines {
                    for p in &line.pieces {
                        if p.start == p.end && p.line.len() == 0 {
                            continue;
                        }
                        let origin = point(laid.origin.x + p.x, laid.origin.y + line.top + p.top - p.rise);
                        match pass {
                            Pass::Background => {
                                let _ = p.line.paint_background(origin, p.line_height, TextAlign::Left, None, window, cx);
                            }
                            Pass::Copies if p.object.is_none() => {
                                let baseline = point(laid.origin.x + p.x, laid.origin.y + line.top + line.baseline - p.rise);
                                paint_copies(spec, p, baseline, window);
                            }
                            Pass::Copies => {}
                            Pass::Text => {
                                let _ = p.line.paint(origin, p.line_height, TextAlign::Left, None, window, cx);
                                if let Some((leader, x, top)) = p.leader.as_ref() {
                                    let at = point(laid.origin.x + p.x + *x, laid.origin.y + line.top + *top - p.rise);
                                    let _ = leader.paint(at, p.line_height, TextAlign::Left, None, window, cx);
                                }
                            }
                        }
                    }
                }
            }
            if spec.runs.iter().any(|r| r.look.underline.is_some()) {
                paint_underlines(laid, window);
            }
            if let Some((letter, at, line_height)) = &laid.drop
                && !*placed
            {
                let _ = letter.paint(laid.origin + *at, *line_height, TextAlign::Left, None, window, cx);
            }
        }
        if *placed && let Some((element, _)) = self.letter.as_mut() {
            element.paint(window, cx);
        }
        for element in &mut self.elements {
            element.paint(window, cx);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Background,
    Copies,
    Text,
}

/// The copies of a piece's letters that its runs ask for, under them.
fn paint_copies(spec: &Spec, p: &Piece, baseline: Point<Pixels>, window: &mut Window) {
    let mut at = 0;
    for r in &spec.runs {
        let (a, b) = (at, at + r.run.len);
        at = b;
        if r.look.copies.is_empty() || b <= p.start || a >= p.end {
            continue;
        }
        for copy in &r.look.copies {
            for run in &p.line.runs {
                for g in run.glyphs.iter().filter(|g| !g.is_emoji && (a..b).contains(&(p.start + g.index))) {
                    let _ = window.paint_glyph(baseline + g.position + copy.offset, run.font_id, g.id, p.line.font_size, copy.color);
                }
            }
        }
    }
}

/// One stretch of underline on a line.
struct Stroke {
    from: Pixels,
    to: Pixels,
    baseline: Pixels,
    size: Pixels,
    underline: FlowUnderline,
    /// The byte it ends at, so the next piece's stretch can join it.
    end: usize,
}

/// Word's underlines: below the baseline by about a tenth of the size,
/// about a sixteenth of it thick, unbroken across a line's spaces (and the
/// gaps a justified line opens) unless only words are underlined, and never
/// under the spaces a line wraps after.
fn paint_underlines(laid: &Laid, window: &mut Window) {
    for o in underline_strokes(laid) {
        stroke(&o, window);
    }
}

/// Each line's underlines, a stroke for each stretch drawn side by side.
fn underline_strokes(laid: &Laid) -> Vec<Stroke> {
    let mut strokes = Vec::new();
    let spec = &laid.spec;
    let text = spec.text.as_ref();
    let mut ranges = Vec::new();
    let mut at = 0;
    for r in &spec.runs {
        if let Some(u) = r.look.underline {
            ranges.push((at, at + r.run.len, u, r.size));
        }
        at += r.run.len;
    }
    for line in &laid.lines {
        let shown_end = line.start + text.get(line.start..line.end).map_or(0, |t| t.trim_end().len());
        let mut open: Option<Stroke> = None;
        let mut pieces: Vec<&Piece> = line.pieces.iter().filter(|p| p.object.is_none() && p.end > p.start).collect();
        pieces.sort_by_key(|p| p.start);
        for p in pieces {
            for &(a, b, underline, size) in ranges.iter().filter(|(a, b, ..)| *a < p.end && *b > p.start) {
                let (s, e) = (a.max(p.start), b.min(p.end).min(shown_end));
                if e <= s {
                    continue;
                }
                let mut spans = Vec::new();
                if underline.words {
                    let mut start = None;
                    for (i, ch) in text[s..e].char_indices() {
                        match (ch.is_whitespace(), start) {
                            (false, None) => start = Some(s + i),
                            (true, Some(from)) => {
                                spans.push((from, s + i));
                                start = None;
                            }
                            _ => {}
                        }
                    }
                    spans.extend(start.map(|from| (from, e)));
                } else {
                    spans.push((s, e));
                }
                for (s, e) in spans {
                    let (left, mut right) = piece_span(&p.line, s - p.start, e - p.start);
                    // A tab's stretch is wider than its glyph.
                    if e == p.end && p.width > p.line.width() {
                        right = right.max(p.width);
                    }
                    let (from, to) = (laid.origin.x + p.x + left, laid.origin.x + p.x + right);
                    let baseline = laid.origin.y + line.top + line.baseline - p.rise;
                    // The next bytes join the stroke where they are drawn
                    // beside it: after it in a left-to-right line, before it
                    // in a right-to-left one, a justified space apart at most.
                    let reach = line.gap + px(0.5);
                    let beside = (from - o_to(&open)).abs() <= reach || (o_from(&open) - to).abs() <= reach;
                    match open.as_mut() {
                        Some(o) if o.underline == underline && o.end == s && o.baseline == baseline && beside => {
                            o.from = o.from.min(from);
                            o.to = o.to.max(to);
                            o.end = e;
                        }
                        _ => {
                            strokes.extend(open.take());
                            open = Some(Stroke { from, to, baseline, size, underline, end: e });
                        }
                    }
                }
            }
        }
        strokes.extend(open.take());
    }
    strokes
}

fn o_to(open: &Option<Stroke>) -> Pixels {
    open.as_ref().map_or(px(f32::MIN), |o| o.to)
}

fn o_from(open: &Option<Stroke>) -> Pixels {
    open.as_ref().map_or(px(f32::MAX), |o| o.from)
}

/// Where bytes `from..to` of a piece are drawn, from its left. Right-to-left
/// glyphs run against byte order, so there it is the span of their glyphs,
/// each reaching to the next one right of it.
fn piece_span(line: &ShapedLine, from: usize, to: usize) -> (Pixels, Pixels) {
    let mut glyphs: Vec<(Pixels, usize)> = line.runs.iter().flat_map(|r| r.glyphs.iter().map(|g| (g.position.x, g.index))).collect();
    if glyphs.windows(2).all(|w| w[0].1 <= w[1].1) {
        return (line.x_for_index(from), line.x_for_index(to));
    }
    glyphs.sort_by(|a, b| f32::from(a.0).total_cmp(&f32::from(b.0)));
    // CoreText hangs a right-to-left word's trailing space left of x = 0.
    let end = glyphs.first().map_or(px(0.), |g| g.0.min(px(0.))) + line.width();
    let mut span: Option<(Pixels, Pixels)> = None;
    for (k, &(x, index)) in glyphs.iter().enumerate() {
        if index >= from && index < to {
            let right = glyphs.get(k + 1).map_or(end, |g| g.0);
            span = Some(span.map_or((x, right), |(a, b)| (a.min(x), b.max(right))));
        }
    }
    span.unwrap_or_default()
}

fn stroke(o: &Stroke, window: &mut Window) {
    let u = o.underline;
    let thick = (o.size * 0.06).max(px(1.)) * if u.heavy { 2.0 } else { 1.0 };
    let top = o.baseline + o.size * 0.1;
    let width = o.to - o.from;
    if width <= px(0.) {
        return;
    }
    if u.stroke == FlowStroke::Wavy {
        // GPUI's wave is three strokes tall. LibreOffice's is about three
        // device pixels, so the stroke is at least half a pixel (one device
        // pixel at 2x).
        let wave = (o.size * 0.03).max(px(0.5)) * if u.heavy { 2.0 } else { 1.0 };
        let tops: &[Pixels] = if u.double { &[top - wave, top + wave * 3.0] } else { &[top] };
        for &y in tops {
            window.paint_underline(point(o.from, y), width, &UnderlineStyle { thickness: wave, color: Some(u.color), wavy: true });
        }
        return;
    }
    let tops: &[Pixels] = &if u.double { [top - thick / 2.0, top + thick * 1.5] } else { [top, top] };
    let count = if u.double { 2 } else { 1 };
    for &y in &tops[..count] {
        // On and off lengths, in thicknesses.
        let pattern: &[f32] = match u.stroke {
            FlowStroke::Solid | FlowStroke::Wavy => &[],
            FlowStroke::Dotted => &[1.0, 1.0],
            FlowStroke::Dash => &[4.0, 3.0],
            FlowStroke::LongDash => &[8.0, 3.0],
            FlowStroke::DotDash => &[4.0, 2.0, 1.0, 2.0],
            FlowStroke::DotDotDash => &[4.0, 2.0, 1.0, 2.0, 1.0, 2.0],
        };
        if pattern.is_empty() {
            window.paint_quad(fill(Bounds::new(point(o.from, y), size(width, thick)), u.color));
            continue;
        }
        let mut x = o.from;
        let mut k = 0;
        while x < o.to {
            let len = thick * pattern[k % pattern.len()];
            if k % 2 == 0 {
                window.paint_quad(fill(Bounds::new(point(x, y), size(len.min(o.to - x), thick)), u.color));
            }
            x += len;
            k += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FlowTab, FlowTabAlign, FlowTabs, Tab, tab_advance};
    use gpui_kit::{TextRun, black, font, px};

    fn tab(after: f32, decimal: Option<f32>) -> Tab {
        let style = TextRun { len: 1, font: font("Carlito"), color: black(), background_color: None, underline: None, strikethrough: None };
        Tab { after: px(after), decimal: decimal.map(px), style, size: px(16.), leader: None }
    }

    fn stops(list: &[(f32, FlowTabAlign, Option<char>)], origin: f32) -> FlowTabs {
        FlowTabs { stops: list.iter().map(|&(x, align, leader)| FlowTab { x: px(x), align, leader }).collect(), interval: px(48.), origin: px(origin) }
    }

    #[test]
    fn a_tab_with_no_stops_reaches_the_next_default_stop() {
        let tabs = stops(&[], 0.);
        assert_eq!(tab_advance(&tabs, &tab(0., None), px(10.), false), (px(38.), None, None));
        // A tab right on a stop goes on to the next one.
        assert_eq!(tab_advance(&tabs, &tab(0., None), px(48.), false), (px(48.), None, None));
    }

    #[test]
    fn stops_line_text_up_left_centered_right_and_on_the_decimal_point() {
        let tabs = stops(&[(96., FlowTabAlign::Left, None), (312., FlowTabAlign::Center, None), (480., FlowTabAlign::Right, Some('.')), (576., FlowTabAlign::Decimal, None)], 0.);
        assert_eq!(tab_advance(&tabs, &tab(40., None), px(20.), false), (px(76.), None, None));
        assert_eq!(tab_advance(&tabs, &tab(40., None), px(100.), false), (px(192.), None, Some(px(312.))));
        // A right stop ends the text on the stop, and its leader fills the gap. The
        // line may run to the stop even when the stop sits past the margin.
        assert_eq!(tab_advance(&tabs, &tab(30., None), px(320.), false), (px(130.), Some('.'), Some(px(480.))));
        assert_eq!(tab_advance(&tabs, &tab(50., Some(20.)), px(500.), false), (px(56.), None, Some(px(576.))));
    }

    #[test]
    fn stops_count_from_the_column_edge_and_default_stops_follow_the_last_custom_one() {
        // The left indent sits 48 px in, so a stop at 96 is 48 px past the line's start.
        let tabs = stops(&[(96., FlowTabAlign::Left, None)], 48.);
        assert_eq!(tab_advance(&tabs, &tab(0., None), px(0.), false), (px(48.), None, None));
        assert_eq!(tab_advance(&tabs, &tab(0., None), px(60.), false), (px(36.), None, None));
    }

    #[test]
    fn a_hanging_indent_is_a_stop_for_the_first_line() {
        // Indent 72 px with a 72 px hang: "2025" ends 30 px into the hang, and the tab takes the text to the indent.
        let tabs = stops(&[(200., FlowTabAlign::Left, None)], 72.);
        assert_eq!(tab_advance(&tabs, &tab(0., None), px(-42.), true), (px(42.), None, None));
        // Text already past the stop gets no width from a right stop.
        let right = stops(&[(100., FlowTabAlign::Right, None)], 0.);
        assert_eq!(tab_advance(&right, &tab(80., None), px(50.), false), (px(0.), None, Some(px(100.))));
    }
}
