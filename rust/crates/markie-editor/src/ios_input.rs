//! The whole document as iOS's text input sees it (iPad lane G, ENG-9434).
//!
//! On the Mac the input method edits the focused leaf only: `ime_text`.
//! On iOS, UIKit's text interaction draws the selection and its handles from
//! the input handler's geometry, and a handle can only reach text the
//! handler exposes. Exposing one leaf kept every selection inside one
//! paragraph. So on iOS the handler exposes every leaf, in reading order,
//! joined by a line break: a handle dragged into another paragraph, list item
//! or table cell extends the selection there, as a mouse drag does on the Mac.
//!
//! Offsets are UTF-16 units of that joined text. An atom (a picture, rule or
//! embed) is one U+FFFC, as inline atoms already are. `DocMap` keeps where
//! each leaf starts, built once per document version.

use std::ops::Range;

/// One leaf's place in the joined text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LeafSpan {
    pub block: usize,
    pub leaf: usize,
    /// Where its text starts, in UTF-16 units of the joined text.
    pub start: usize,
    /// Its length in UTF-16 units. The line break after it is not counted.
    pub len: usize,
}

/// Where every leaf sits in the joined text, for one document version.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DocMap {
    /// What the map was built from: the editor's version, the blocks'
    /// address and count. A loaded document gets a new map.
    pub key: (u64, usize, usize),
    pub spans: Vec<LeafSpan>,
}

impl DocMap {
    /// Lays out leaves given in reading order as (block, leaf, UTF-16 length).
    pub fn build(key: (u64, usize, usize), leaves: impl IntoIterator<Item = (usize, usize, usize)>) -> DocMap {
        let mut start = 0;
        let mut spans = Vec::new();
        for (block, leaf, len) in leaves {
            if !spans.is_empty() {
                start += 1;
            }
            spans.push(LeafSpan { block, leaf, start, len });
            start += len;
        }
        DocMap { key, spans }
    }

    /// The joined text's length.
    pub fn len(&self) -> usize {
        self.spans.last().map_or(0, |s| s.start + s.len)
    }

    /// The leaf an offset falls in, and the offset inside it. An offset on
    /// the line break after a leaf is that leaf's end.
    pub fn locate(&self, offset: usize) -> Option<(usize, usize)> {
        if self.spans.is_empty() {
            return None;
        }
        let index = self.spans.partition_point(|s| s.start <= offset).saturating_sub(1);
        let span = &self.spans[index];
        Some((index, offset.saturating_sub(span.start).min(span.len)))
    }

    /// The span of a leaf, by its key.
    pub fn index_of(&self, block: usize, leaf: usize) -> Option<usize> {
        self.spans.binary_search_by(|s| (s.block, s.leaf).cmp(&(block, leaf))).ok()
    }

    /// The joined offset of a UTF-16 offset inside a leaf.
    pub fn offset(&self, block: usize, leaf: usize, local: usize) -> Option<usize> {
        let span = &self.spans[self.index_of(block, leaf)?];
        Some(span.start + local.min(span.len))
    }

    /// The leaves a range touches, with the part of each it covers (in the
    /// leaf's own UTF-16 units), and whether the range also covers the line
    /// break after it.
    pub fn pieces(&self, range: Range<usize>) -> Vec<(usize, Range<usize>, bool)> {
        let Some((first, _)) = self.locate(range.start) else { return Vec::new() };
        let mut out = Vec::new();
        for (index, span) in self.spans.iter().enumerate().skip(first) {
            if span.start > range.end {
                break;
            }
            let a = range.start.max(span.start) - span.start;
            let b = range.end.min(span.start + span.len).max(span.start) - span.start;
            let a = a.min(b);
            let brk = span.start + span.len;
            let covers_break = index + 1 < self.spans.len() && range.start <= brk && brk < range.end;
            out.push((index, a..b, covers_break));
        }
        out
    }
}

/// The joined text of a range: each leaf's part from `leaf_text`, and a
/// line break wherever the range covers one. Exactly `range.len()` UTF-16
/// units long; a range that starts or ends inside a surrogate pair gets a
/// replacement character for that half, so the length still holds.
pub(crate) fn joined_text(map: &DocMap, range: Range<usize>, mut leaf_text: impl FnMut(usize, usize) -> String) -> String {
    let range = range.start.min(map.len())..range.end.min(map.len()).max(range.start.min(map.len()));
    let mut units: Vec<u16> = Vec::with_capacity(range.len());
    for (index, part, covers_break) in map.pieces(range) {
        let span = &map.spans[index];
        if !part.is_empty() {
            let text: Vec<u16> = leaf_text(span.block, span.leaf).encode_utf16().collect();
            let end = part.end.min(text.len());
            let start = part.start.min(end);
            units.extend_from_slice(&text[start..end]);
            // A leaf shorter than its span (it changed since the map was
            // built) is padded, so the length still holds.
            units.extend(std::iter::repeat_n(u16::from(b' '), part.len() - (end - start)));
        }
        if covers_break {
            units.push(u16::from(b'\n'));
        }
    }
    String::from_utf16_lossy(&units)
}

#[cfg(target_os = "ios")]
mod view {
    use super::*;
    use crate::RichView;
    use gpui_kit::*;
    use markie_rich::edit::Unit;
    use markie_rich::editor::{LeafKind, Pos};

    impl RichView {
        /// The joined text's map for the document as it is now.
        pub(crate) fn ios_map(&self) -> std::cell::Ref<'_, DocMap> {
            let e = &self.editor;
            let key = (e.version, e.doc.blocks.as_ptr() as usize, e.block_count());
            if self.ios_doc.borrow().key != key || self.ios_doc.borrow().spans.is_empty() {
                let mut leaves = Vec::new();
                for b in 0..e.block_count() {
                    for l in 0..e.leaves_of(b).len() {
                        leaves.push((b, l, self.ios_leaf_text(b, l).encode_utf16().count()));
                    }
                }
                *self.ios_doc.borrow_mut() = DocMap::build(key, leaves);
            }
            self.ios_doc.borrow()
        }

        /// A leaf's text as the input system sees it: atoms are U+FFFC, and
        /// a picture, rule or embed is one.
        pub(crate) fn ios_leaf_text(&self, block: usize, leaf: usize) -> String {
            if self.editor.kind(Pos::new(block, leaf, 0)) == Some(LeafKind::Atom) {
                return '\u{fffc}'.to_string();
            }
            self.editor
                .units(block, leaf)
                .iter()
                .map(|u| match u {
                    Unit::Char(c, _) => *c,
                    Unit::Atom(_) => '\u{fffc}',
                })
                .collect()
        }

        /// A position's offset in the joined text.
        pub(crate) fn ios_offset(&self, p: Pos) -> usize {
            let local = Self::unit_to_utf16(&self.ios_leaf_text(p.block, p.leaf), p.offset);
            self.ios_map().offset(p.block, p.leaf, local).unwrap_or(0)
        }

        /// The position at an offset of the joined text.
        pub(crate) fn ios_pos(&self, offset: usize) -> Pos {
            let found = {
                let map = self.ios_map();
                map.locate(offset).map(|(index, local)| (map.spans[index].block, map.spans[index].leaf, local))
            };
            let Some((block, leaf, local)) = found else { return self.editor.head };
            let unit = Self::utf16_to_unit(&self.ios_leaf_text(block, leaf), local);
            self.editor.clamp(Pos::new(block, leaf, unit))
        }

        pub(crate) fn ios_text_for_range(&self, range: Range<usize>, adjusted: &mut Option<Range<usize>>) -> Option<String> {
            let map = self.ios_map();
            let end = range.end.min(map.len());
            let start = range.start.min(end);
            *adjusted = Some(start..end);
            Some(joined_text(&map, start..end, |b, l| self.ios_leaf_text(b, l)))
        }

        pub(crate) fn ios_selected_text_range(&self) -> Option<UTF16Selection> {
            let (a, b) = self.editor.range();
            Some(UTF16Selection {
                range: self.ios_offset(a)..self.ios_offset(b),
                reversed: self.editor.head < self.editor.anchor,
            })
        }

        pub(crate) fn ios_marked_text_range(&self) -> Option<Range<usize>> {
            let (m, len) = self.marked?;
            let start = self.ios_offset(m);
            Some(start..self.ios_offset(Pos { offset: m.offset + len, ..m }))
        }

        /// Select what an input range names: across leaves if it says so.
        pub(crate) fn ios_select_utf16(&mut self, range: Option<Range<usize>>) {
            let (a, b) = match range {
                Some(r) => (self.ios_pos(r.start), self.ios_pos(r.end)),
                None => match self.marked {
                    Some((m, len)) => (m, Pos { offset: m.offset + len, ..m }),
                    None => return,
                },
            };
            self.editor.set_selection(a, b);
        }

        pub(crate) fn ios_set_selected_text_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
            if self.marked.is_some() {
                return;
            }
            let (a, b) = (self.ios_pos(range.start), self.ios_pos(range.end));
            self.editor.set_selection(a, b);
            cx.notify();
        }

        /// The caret before a position, two pixels wide, as on the Mac.
        fn ios_caret(&self, p: Pos) -> Option<Bounds<Pixels>> {
            if self.editor.kind(p) == Some(LeafKind::Atom) {
                let b = self.store.borrow().atoms.get(&(p.block, p.leaf)).copied()?;
                let x = if p.offset == 0 { b.left() } else { b.right() };
                return Some(Bounds::new(point(x, b.top()), size(px(2.), b.size.height)));
            }
            let pl = self.placement(p)?;
            let c = pl.laid.caret(p.offset.min(pl.laid.len), false);
            Some(Bounds::new(point(pl.bounds.origin.x + c.origin.x, pl.bounds.origin.y + c.origin.y), size(px(2.), c.size.height)))
        }

        pub(crate) fn ios_selection_rects(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
            // Lane H (ENG-9447): a picture selected on its own shows the
            // Mac's frame and four resize corners. UIKit would draw its
            // grabbers on two of those corners, and they take the finger
            // before GPUI sees it, so it gets no rects and draws no grabbers.
            if self.ios_lone_picture_selected(&range) {
                return Vec::new();
            }
            self.ios_range_rects(range)
        }

        /// Whether `range` is exactly the selected picture, one that shows
        /// resize corners (render.rs `render_image`).
        fn ios_lone_picture_selected(&self, range: &Range<usize>) -> bool {
            let Some(atom) = self.editor.selected_atom() else { return false };
            if self.read_only || range.len() != 1 || self.ios_pos(range.start) != atom {
                return false;
            }
            matches!(
                self.editor.leaf_node(atom),
                Some(markie_rich::Node::Image { src, .. })
                    if markie_rich::html::media_kind(src) == markie_rich::html::MediaKind::Image
            )
        }

        fn ios_range_rects(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
            let pieces = {
                let map = self.ios_map();
                map.pieces(range)
                    .into_iter()
                    .map(|(index, part, _)| (map.spans[index].block, map.spans[index].leaf, part))
                    .collect::<Vec<_>>()
            };
            let mut out = Vec::new();
            for (block, leaf, part) in pieces {
                if part.is_empty() {
                    continue;
                }
                let p = Pos::new(block, leaf, 0);
                if self.editor.kind(p) == Some(LeafKind::Atom) {
                    out.extend(self.store.borrow().atoms.get(&(block, leaf)).copied());
                    continue;
                }
                let Some(pl) = self.placement(p) else { continue };
                let s = self.ios_leaf_text(block, leaf);
                let units = Self::utf16_to_unit(&s, part.start)..Self::utf16_to_unit(&s, part.end);
                let o = pl.bounds.origin;
                out.extend(
                    pl.laid
                        .selection_rects(units)
                        .into_iter()
                        .map(|r| Bounds::new(point(o.x + r.origin.x, o.y + r.origin.y), r.size)),
                );
            }
            out
        }

        pub(crate) fn ios_bounds_for_range(&self, range: Range<usize>) -> Option<Bounds<Pixels>> {
            // iOS asks for the first line of a range (`firstRectForRange`)
            // to place the edit menu.
            if !range.is_empty() {
                if let Some(first) = self.ios_range_rects(range.clone()).into_iter().next() {
                    return Some(first);
                }
            }
            self.ios_caret(self.ios_pos(range.start))
        }

        pub(crate) fn ios_character_index_for_point(&self, point: Point<Pixels>) -> Option<usize> {
            let p = self.hit(point)?;
            Some(self.ios_offset(p))
        }

        pub(crate) fn ios_text_length(&self) -> usize {
            self.ios_map().len()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> DocMap {
        // "Hi" / "" / "abc", as (block, leaf, len): blocks 0, 2 and 3.
        DocMap::build((0, 0, 0), [(0, 0, 2), (2, 0, 0), (3, 1, 3)])
    }

    fn text(block: usize, _leaf: usize) -> String {
        match block {
            0 => "Hi".into(),
            2 => String::new(),
            _ => "abc".into(),
        }
    }

    #[test]
    fn leaves_are_joined_by_line_breaks() {
        let m = map();
        assert_eq!(m.len(), 2 + 1 + 0 + 1 + 3);
        assert_eq!(joined_text(&m, 0..m.len(), text), "Hi\n\nabc");
        assert_eq!(joined_text(&m, 1..5, text), "i\n\na");
        assert_eq!(joined_text(&m, 2..2, text), "");
        assert_eq!(joined_text(&m, 4..7, text), "abc");
        // Past the end is clamped.
        assert_eq!(joined_text(&m, 5..50, text), "bc");
    }

    #[test]
    fn offsets_map_to_leaves_and_back() {
        let m = map();
        assert_eq!(m.locate(0), Some((0, 0)));
        assert_eq!(m.locate(2), Some((0, 2)));
        // The empty paragraph sits between the two breaks.
        assert_eq!(m.locate(3), Some((1, 0)));
        assert_eq!(m.locate(4), Some((2, 0)));
        assert_eq!(m.locate(7), Some((2, 3)));
        assert_eq!(m.locate(99), Some((2, 3)));
        assert_eq!(m.offset(3, 1, 2), Some(6));
        assert_eq!(m.offset(2, 0, 0), Some(3));
        assert_eq!(m.offset(1, 0, 0), None);
        assert_eq!(m.index_of(3, 1), Some(2));
    }

    #[test]
    fn pieces_name_each_leaf_a_range_touches() {
        let m = map();
        assert_eq!(m.pieces(1..5), vec![(0, 1..2, true), (1, 0..0, true), (2, 0..1, false)]);
        assert_eq!(m.pieces(0..2), vec![(0, 0..2, false)]);
        assert_eq!(m.pieces(2..2), vec![(0, 2..2, false)]);
    }

    #[test]
    fn a_split_surrogate_pair_keeps_the_length() {
        let m = DocMap::build((0, 0, 0), [(0, 0, 3)]);
        let s = joined_text(&m, 0..2, |_, _| "a😀".into());
        assert_eq!(s.encode_utf16().count(), 2);
        assert!(s.starts_with('a'));
    }
}
