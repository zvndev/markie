//! The element that draws one leaf with `layout.rs`, and records where it
//! landed so clicks, the caret and the input method can find it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::*;

use super::layout::{Laid, LeafSpec, layout};

/// (block, leaf) to where the leaf was drawn last frame.
pub type LeafKey = (usize, usize);

#[derive(Clone)]
pub struct Placement {
    pub bounds: Bounds<Pixels>,
    pub laid: Rc<Laid>,
}

#[derive(Default)]
pub struct Store {
    pub leaves: HashMap<LeafKey, Placement>,
    /// Atoms (pictures, rules, embeds) by key, for clicks and scrolling.
    pub atoms: HashMap<LeafKey, Bounds<Pixels>>,
    /// Each drawn block's bounds, for the heights of blocks not drawn.
    pub blocks: HashMap<usize, Bounds<Pixels>>,
    /// Each table's box width when last drawn, by its block and path: the
    /// room its columns share. Kept from frame to frame.
    pub tables: HashMap<(usize, Vec<usize>), f32>,
    /// Each table drawn this frame: its box, the rows' left edge and width,
    /// and whether it scrolls (for the scene report).
    pub table_boxes: HashMap<(usize, Vec<usize>), (Bounds<Pixels>, Pixels, f32, bool)>,
    /// Each table cell's widest word (its min-content width less padding),
    /// for the scene report.
    pub table_words: HashMap<LeafKey, f32>,
    /// The frame these were drawn in; older entries are stale.
    pub frame: u64,
}

pub type SharedStore = Rc<RefCell<Store>>;

/// What to draw over the text.
#[derive(Clone, Default)]
pub struct Deco {
    pub selection: Option<Range<usize>>,
    pub caret: Option<(usize, bool)>,
    pub finds: Vec<(Range<usize>, bool)>,
    pub marked: Option<Range<usize>>,
    /// Misspelled words (spell.rs), underlined with red dots.
    pub misspelled: Vec<Range<usize>>,
    pub selection_color: Hsla,
    pub caret_color: Hsla,
    pub find_color: Hsla,
    pub find_current_color: Hsla,
    /// Peers' selections in their colours (live rooms).
    pub remote_selections: Vec<(Range<usize>, Hsla)>,
    /// Peers' carets: unit, colour, name, and the name tag's opacity.
    pub remote_carets: Vec<(usize, Hsla, SharedString, f32)>,
    /// Commented passages (local comments).
    pub marks: Vec<(Range<usize>, Hsla)>,
}

type WrapCache = Rc<RefCell<Option<(Pixels, Rc<Laid>)>>>;

/// Position-independent runs and their most recent wrapping. Neither the
/// placement store nor transient decorations are held across frames.
#[derive(Clone)]
pub(crate) struct PreparedLeaf {
    thumbnail: bool,
    pub(crate) spec: Rc<LeafSpec>,
    cache: WrapCache,
}

impl PreparedLeaf {
    pub fn new(spec: LeafSpec, thumbnail: bool) -> Self {
        Self { thumbnail, spec: Rc::new(spec), cache: Rc::new(RefCell::new(None)) }
    }

    pub fn element(self, key: LeafKey, deco: Deco, store: SharedStore) -> LeafElement {
        LeafElement { key, prepared: self, deco, store }
    }
}

pub struct LeafElement {
    key: LeafKey,
    prepared: PreparedLeaf,
    deco: Deco,
    store: SharedStore,
}

impl LeafElement {
    pub fn new(key: LeafKey, spec: LeafSpec, deco: Deco, store: SharedStore) -> Self {
        PreparedLeaf::new(spec, false).element(key, deco, store)
    }
}

impl IntoElement for LeafElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for LeafElement {
    type RequestLayoutState = ();
    type PrepaintState = Option<Rc<Laid>>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let spec = self.prepared.spec.clone();
        let cache = self.prepared.cache.clone();
        let id = window.request_measured_layout(style, move |known, available, window, _cx| {
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(w) => w,
                _ => px(600.),
            });
            if let Some((w, laid)) = cache.borrow().as_ref()
                && (*w - width).abs() < px(0.5)
            {
                return size(width, laid.height);
            }
            let laid = Rc::new(layout(&spec, width, window));
            let h = laid.height;
            *cache.borrow_mut() = Some((width, laid));
            size(width, h)
        });
        let _ = cx;
        (id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let cached = self.prepared.cache.borrow().as_ref().filter(|(w, _)| (*w - bounds.size.width).abs() < px(0.5)).map(|(_, l)| l.clone());
        let laid = cached.unwrap_or_else(|| Rc::new(layout(&self.prepared.spec, bounds.size.width, window)));
        self.store.borrow_mut().leaves.insert(self.key, Placement { bounds, laid: laid.clone() });
        Some(laid)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        laid: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(laid) = laid.take() else { return };
        // A clipped card can still need measurement, but none of the text
        // outside its mask needs glyphs. Allow ink just beyond a line box.
        if self.prepared.thumbnail {
            let mask = window.content_mask().bounds;
            if bounds.bottom() + px(8.) < mask.top() || bounds.top() > mask.bottom() + px(8.) {
                return;
            }
        }
        let o = bounds.origin;
        let at = |b: Bounds<Pixels>| Bounds::new(point(o.x + b.origin.x, o.y + b.origin.y), b.size);
        for (r, current) in &self.deco.finds {
            let color = if *current { self.deco.find_current_color } else { self.deco.find_color };
            for b in laid.selection_rects(r.clone()) {
                window.paint_quad(fill(at(b), color));
            }
        }
        for (r, color) in self.deco.marks.iter().chain(&self.deco.remote_selections) {
            for b in laid.selection_rects(r.clone()) {
                window.paint_quad(fill(at(b), *color).corner_radii(px(2.)));
            }
        }
        if let Some(sel) = &self.deco.selection {
            for b in laid.selection_rects(sel.clone()) {
                window.paint_quad(fill(at(b), self.deco.selection_color));
            }
        }
        laid.paint(o, window, cx);
        for r in &self.deco.misspelled {
            for b in laid.selection_rects(r.clone()) {
                // Chromium's spelling marker: a row of red dots under the word.
                let y = b.origin.y + b.size.height - px(2.);
                let mut x = b.origin.x;
                while x + px(2.) <= b.origin.x + b.size.width {
                    window.paint_quad(fill(at(Bounds::new(point(x, y), size(px(1.5), px(1.5)))), gpui_kit::rgb(0xe5484d)));
                    x += px(3.);
                }
            }
        }
        for (u, color, name, label) in &self.deco.remote_carets {
            let c = laid.caret((*u).min(laid.len), false);
            // `.collaboration-carets__caret`: 1px borders either side.
            let bar = Bounds::new(point(c.origin.x - px(1.), c.origin.y), size(px(2.), c.size.height));
            window.paint_quad(fill(at(bar), *color));
            if *label > 0.01 {
                // `.collaboration-carets__label`: 10px semibold, 1px 5px 2px
                // padding, 4 4 4 0 corners, 1.3em above the caret.
                let font = Font { weight: FontWeight::SEMIBOLD, ..window.text_style().font() };
                let run = TextRun { len: name.len(), font, color: hsla(0., 0., 0., 0.8 * label), background_color: None, underline: None, strikethrough: None };
                let shaped = window.text_system().shape_line(name.clone(), px(10.), &[run], None);
                let h = px(12.) + px(3.);
                let w = shaped.width + px(10.);
                let tag = Bounds::new(point(c.origin.x - px(1.), c.origin.y - px(13.)), size(w, h));
                let mut bg = *color;
                bg.a *= *label;
                window.paint_quad(fill(at(tag), bg).corner_radii(Corners { top_left: px(4.), top_right: px(4.), bottom_right: px(4.), bottom_left: px(0.) }));
                let t = at(tag);
                let _ = shaped.paint(point(t.origin.x + px(5.), t.origin.y + px(1.)), px(12.), TextAlign::Left, None, window, cx);
            }
        }
        if let Some(m) = &self.deco.marked {
            for b in laid.selection_rects(m.clone()) {
                let line = Bounds::new(point(b.origin.x, b.origin.y + b.size.height - px(2.)), size(b.size.width, px(1.)));
                window.paint_quad(fill(at(line), self.deco.caret_color));
            }
        }
        if let Some((u, upstream)) = self.deco.caret {
            let c = laid.caret(u.min(laid.len), upstream);
            // A little shorter than the line, centred, like a text caret.
            let inset = (c.size.height * 0.12).min(px(4.));
            let b = Bounds::new(point(c.origin.x, c.origin.y + inset), size(px(1.5), c.size.height - inset * 2.));
            window.paint_quad(fill(at(b), self.deco.caret_color));
        }
    }
}
