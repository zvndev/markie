//! The whole Word document as iOS's text input sees it (iPad lane G,
//! ENG-9434). A child of `view`, so it reaches the view's own state.
//!
//! On the Mac the input method edits the focus paragraph only. On iOS,
//! UIKit's text interaction draws the selection and its handles from the
//! input handler's geometry, and a handle can only reach text the handler
//! exposes. So on iOS the handler exposes every paragraph, in document
//! order, joined by a line break, and a handle dragged into another
//! paragraph extends the selection there, as a mouse drag does on the Mac.
//! Offsets are UTF-16 units of that joined text.

use std::collections::HashMap;
use std::ops::Range;

/// Where each paragraph's display text sits in the joined text.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct WordMap {
    /// What it was built from: the editor's generation, the paragraphs'
    /// address, the Original view, and the marked text.
    pub key: Option<MapKey>,
    pub ids: Vec<String>,
    pub starts: Vec<usize>,
    pub lens: Vec<usize>,
    pub index: HashMap<String, usize>,
}

pub(super) type MapKey = (u64, usize, bool, Option<(String, usize, usize, String)>);

impl WordMap {
    /// Lays out paragraphs given in order as (id, UTF-16 length of their
    /// display text).
    pub fn build(key: MapKey, paragraphs: impl IntoIterator<Item = (String, usize)>) -> WordMap {
        let mut map = WordMap { key: Some(key), ..WordMap::default() };
        let mut start = 0;
        for (i, (id, len)) in paragraphs.into_iter().enumerate() {
            if i > 0 {
                start += 1;
            }
            map.index.insert(id.clone(), i);
            map.ids.push(id);
            map.starts.push(start);
            map.lens.push(len);
            start += len;
        }
        map
    }

    pub fn len(&self) -> usize {
        self.starts.last().map_or(0, |s| s + self.lens.last().copied().unwrap_or(0))
    }

    /// The paragraph an offset falls in, and the UTF-16 offset inside it.
    /// An offset on the line break after a paragraph is that paragraph's end.
    pub fn locate(&self, offset: usize) -> Option<(usize, usize)> {
        if self.starts.is_empty() {
            return None;
        }
        let i = self.starts.partition_point(|&s| s <= offset).saturating_sub(1);
        Some((i, offset.saturating_sub(self.starts[i]).min(self.lens[i])))
    }

    /// The paragraphs a range touches: each one's part (in its own UTF-16
    /// units) and whether the range covers the line break after it.
    pub fn pieces(&self, range: Range<usize>) -> Vec<(usize, Range<usize>, bool)> {
        let Some((first, _)) = self.locate(range.start) else { return Vec::new() };
        let mut out = Vec::new();
        for i in first..self.starts.len() {
            let (start, len) = (self.starts[i], self.lens[i]);
            if start > range.end {
                break;
            }
            let b = range.end.min(start + len).max(start) - start;
            let a = (range.start.max(start) - start).min(b);
            let brk = start + len;
            let covers_break = i + 1 < self.starts.len() && range.start <= brk && brk < range.end;
            out.push((i, a..b, covers_break));
        }
        out
    }
}

#[cfg(target_os = "ios")]
mod imp {
    use super::*;
    use crate::text;
    use crate::view::WordView;
    use gpui_kit::*;
    use markie_office::model::TextPosition;

    impl WordView {
        /// The joined text's map for the document as it is now.
        pub(in crate::view) fn ios_map(&self) -> std::cell::Ref<'_, WordMap> {
            let doc = self.editor.doc();
            let composition = self.composition.as_ref().map(|c| (c.paragraph_id.clone(), c.start, c.end, c.text.clone()));
            let key = (self.editor.generation(), doc.paragraphs.as_ptr() as usize, self.editor.original_view, composition);
            if self.ios_doc.borrow().key.as_ref() != Some(&key) {
                let paragraphs: Vec<_> = doc.paragraphs.iter().map(|p| (p.id.clone(), text::utf16_len(&self.display_text(p)))).collect();
                *self.ios_doc.borrow_mut() = WordMap::build(key, paragraphs);
            }
            self.ios_doc.borrow()
        }

        fn ios_display(&self, id: &str) -> String {
            self.editor.paragraph(id).map(|p| self.display_text(p)).unwrap_or_default()
        }

        /// A position (display bytes in its paragraph) in the joined text.
        fn ios_offset(&self, id: &str, bytes: usize) -> usize {
            let local = text::utf8_to_utf16(&self.ios_display(id), bytes);
            let map = self.ios_map();
            map.index.get(id).map_or(0, |&i| map.starts[i] + local.min(map.lens[i]))
        }

        /// The paragraph and display byte offset at an offset of the joined text.
        fn ios_position(&self, offset: usize) -> Option<TextPosition> {
            let (id, local) = {
                let map = self.ios_map();
                let (i, local) = map.locate(offset)?;
                (map.ids[i].clone(), local)
            };
            let bytes = text::utf16_to_utf8(&self.ios_display(&id), local);
            Some(TextPosition { paragraph_id: id, offset: bytes })
        }

        pub(in crate::view) fn ios_text_for_range(&self, range: Range<usize>, adjusted: &mut Option<Range<usize>>) -> Option<String> {
            let map = self.ios_map();
            let end = range.end.min(map.len());
            let start = range.start.min(end);
            *adjusted = Some(start..end);
            let mut units: Vec<u16> = Vec::with_capacity(end - start);
            for (i, part, covers_break) in map.pieces(start..end) {
                if !part.is_empty() {
                    let shown: Vec<u16> = self.ios_display(&map.ids[i]).encode_utf16().collect();
                    let b = part.end.min(shown.len());
                    let a = part.start.min(b);
                    units.extend_from_slice(&shown[a..b]);
                    units.extend(std::iter::repeat_n(u16::from(b' '), part.len() - (b - a)));
                }
                if covers_break {
                    units.push(u16::from(b'\n'));
                }
            }
            Some(String::from_utf16_lossy(&units))
        }

        pub(in crate::view) fn ios_selected_text_range(&self) -> Option<UTF16Selection> {
            if self.composition.is_some() {
                let id = self.editor.focus.paragraph_id.clone();
                let selection = self.display_selection();
                return Some(UTF16Selection { range: self.ios_offset(&id, selection.start)..self.ios_offset(&id, selection.end), reversed: false });
            }
            let (start, end) = self.editor.ordered();
            let reversed = start != self.editor.anchor;
            Some(UTF16Selection {
                range: self.ios_offset(&start.paragraph_id, start.offset)..self.ios_offset(&end.paragraph_id, end.offset),
                reversed,
            })
        }

        pub(in crate::view) fn ios_marked_text_range(&self) -> Option<Range<usize>> {
            let c = self.composition.as_ref()?;
            Some(self.ios_offset(&c.paragraph_id, c.start)..self.ios_offset(&c.paragraph_id, c.start + c.text.len()))
        }

        /// The two ends of an input range, in document order.
        pub(in crate::view) fn ios_positions(&self, range: Range<usize>) -> Option<(TextPosition, TextPosition)> {
            Some((self.ios_position(range.start)?, self.ios_position(range.end)?))
        }

        pub(in crate::view) fn ios_set_selected_text_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
            if self.composition.is_some() {
                return;
            }
            let Some((start, end)) = self.ios_positions(range) else { return };
            self.editor.select(start, end);
            self.changed(window, cx);
        }

        pub(in crate::view) fn ios_selection_rects(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
            let pieces = {
                let map = self.ios_map();
                map.pieces(range).into_iter().map(|(i, part, _)| (map.ids[i].clone(), part)).collect::<Vec<_>>()
            };
            let painted = self.painted.borrow();
            let mut out = Vec::new();
            for (id, part) in pieces {
                if part.is_empty() {
                    continue;
                }
                let Some(item) = painted.get(&id) else { continue };
                let shown = self.ios_display(&id);
                out.extend(item.layout.selection_rects(text::utf16_range_to_utf8(&shown, part)));
            }
            out
        }

        pub(in crate::view) fn ios_bounds_for_range(&self, range: Range<usize>) -> Option<Bounds<Pixels>> {
            // iOS asks for the first line of a range to place the edit menu.
            if !range.is_empty() {
                if let Some(first) = self.ios_selection_rects(range.clone()).into_iter().next() {
                    return Some(first);
                }
            }
            let position = self.ios_position(range.start)?;
            let painted = self.painted.borrow();
            let item = painted.get(&position.paragraph_id)?;
            let (start, line_height) = item.layout.caret(position.offset);
            Some(Bounds::from_corners(start, point(start.x + px(1.), start.y + line_height)))
        }

        pub(in crate::view) fn ios_character_index_for_point(&self, position: Point<Pixels>) -> Option<usize> {
            let hit = self.hit(position)?;
            Some(self.ios_offset(&hit.paragraph_id, hit.offset))
        }

        pub(in crate::view) fn ios_text_length(&self) -> usize {
            self.ios_map().len()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> WordMap {
        WordMap::build((0, 0, false, None), [("a".to_string(), 5), ("b".to_string(), 0), ("c".to_string(), 3)])
    }

    #[test]
    fn paragraphs_are_joined_by_line_breaks() {
        let m = map();
        assert_eq!(m.len(), 5 + 1 + 0 + 1 + 3);
        assert_eq!(m.locate(5), Some((0, 5)));
        assert_eq!(m.locate(6), Some((1, 0)));
        assert_eq!(m.locate(7), Some((2, 0)));
        assert_eq!(m.locate(100), Some((2, 3)));
        assert_eq!(m.index["c"], 2);
    }

    #[test]
    fn pieces_cover_each_paragraph_a_range_touches() {
        let m = map();
        assert_eq!(m.pieces(3..8), vec![(0, 3..5, true), (1, 0..0, true), (2, 0..1, false)]);
        assert_eq!(m.pieces(0..5), vec![(0, 0..5, false)]);
        assert_eq!(m.pieces(10..10), vec![(2, 3..3, false)]);
    }
}
