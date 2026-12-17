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
    /// The `WordEditor::structure_generation` and `text_seq` this map reflects,
    /// so in-place typing only re-measures the touched paragraphs.
    pub structure_generation: u64,
    pub text_seq: u64,
    pub ids: Vec<String>,
    pub starts: Vec<usize>,
    pub lens: Vec<usize>,
    pub index: HashMap<String, usize>,
}

pub(super) type MapKey = (u64, usize, bool, Option<(String, usize, usize, String)>);

impl WordMap {
    /// Lays out paragraphs given in order as (id, UTF-16 length of their
    /// display text).
    pub fn build(key: MapKey, structure_generation: u64, text_seq: u64, paragraphs: impl IntoIterator<Item = (String, usize)>) -> WordMap {
        let mut map = WordMap { key: Some(key), structure_generation, text_seq, ..WordMap::default() };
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

    /// Incrementally update the UTF-16 lengths of touched paragraphs and shift
    /// following paragraph starts without rebuilding `ids` or `index`.
    pub fn update_lengths(&mut self, key: MapKey, text_seq: u64, updates: &[(usize, usize)]) -> bool {
        let mut min_idx: Option<usize> = None;
        for &(idx, new_len) in updates {
            if idx >= self.lens.len() {
                return false;
            }
            if self.lens[idx] != new_len {
                self.lens[idx] = new_len;
                min_idx = Some(min_idx.map_or(idx, |m| m.min(idx)));
            }
        }
        if let Some(first) = min_idx {
            let mut start = self.starts[first] + self.lens[first];
            for i in (first + 1)..self.starts.len() {
                start += 1;
                self.starts[i] = start;
                start += self.lens[i];
            }
        }
        self.key = Some(key);
        self.text_seq = text_seq;
        true
    }

    /// Incrementally splice `old_count` paragraphs starting at `first` with
    /// `inserted` `(id, utf16_len)` entries, keeping `ids`, `starts`, `lens`,
    /// and `index` consistent without rebuilding the whole map.
    pub fn splice(
        &mut self,
        first: usize,
        old_count: usize,
        removed_ids: &[String],
        inserted: impl IntoIterator<Item = (String, usize)>,
    ) -> bool {
        if first + old_count > self.ids.len() || removed_ids.len() != old_count {
            return false;
        }
        let inserted: Vec<(String, usize)> = inserted.into_iter().collect();
        let new_count = inserted.len();
        for id in removed_ids {
            self.index.remove(id);
        }
        let delta = new_count as isize - old_count as isize;
        if delta != 0 {
            let shift_from = first + old_count;
            for v in self.index.values_mut() {
                if *v >= shift_from {
                    *v = (*v as isize + delta) as usize;
                }
            }
        }
        self.ids.splice(first..first + old_count, inserted.iter().map(|(id, _)| id.clone()));
        self.lens.splice(first..first + old_count, inserted.iter().map(|(_, len)| *len));
        self.starts.splice(first..first + old_count, std::iter::repeat_n(0, new_count));
        for (k, (id, _)) in inserted.iter().enumerate() {
            self.index.insert(id.clone(), first + k);
        }
        if !self.starts.is_empty() {
            let start_idx = first.min(self.starts.len() - 1);
            let mut start = if start_idx == 0 {
                0
            } else {
                self.starts[start_idx - 1] + self.lens[start_idx - 1] + 1
            };
            for i in start_idx..self.starts.len() {
                self.starts[i] = start;
                start += self.lens[i] + 1;
            }
        }
        true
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
    use crate::editor::IncrementalEdit;
    use crate::text;
    use crate::view::WordView;
    use gpui_kit::*;
    use markie_office::model::TextPosition;
    use std::collections::HashSet;

    impl WordView {
        fn display_utf16_len(&self, paragraph: &markie_office::model::Paragraph) -> usize {
            let shown = self.editor.shown_text_str(paragraph);
            match &self.composition {
                Some(c) if c.paragraph_id == paragraph.id && c.end <= shown.len() => {
                    text::utf16_len(&shown[..c.start]) + text::utf16_len(&c.text) + text::utf16_len(&shown[c.end..])
                }
                _ => text::utf16_len(shown),
            }
        }

        /// The joined text's map for the document as it is now.
        pub(in crate::view) fn ios_map(&self) -> std::cell::Ref<'_, WordMap> {
            let doc = self.editor.doc();
            let composition = self.composition.as_ref().map(|c| (c.paragraph_id.clone(), c.start, c.end, c.text.clone()));
            let key = (self.editor.generation(), doc.paragraphs.as_ptr() as usize, self.editor.original_view, composition);
            let structure_gen = self.editor.structure_generation();
            let text_seq = self.editor.text_seq();
            let needs_update = {
                let map = self.ios_doc.borrow();
                map.key.as_ref() != Some(&key) || map.structure_generation != structure_gen
            };
            if needs_update {
                let mut map = self.ios_doc.borrow_mut();
                let updated = if let Some(old_key) = map.key.clone()
                    && old_key.2 == key.2
                    && map.structure_generation == structure_gen
                    && let Some(edits) = self.editor.incremental_edits_since(map.text_seq)
                {
                    let mut dirty_ids: HashSet<String> = HashSet::new();
                    let mut ok = true;
                    for edit in edits {
                        match edit {
                            IncrementalEdit::Text(ids) => {
                                dirty_ids.extend(ids);
                            }
                            IncrementalEdit::ParagraphSplice { first, old_count, removed_ids, inserted_ids, .. } => {
                                for rid in &removed_ids {
                                    dirty_ids.remove(rid);
                                }
                                let placeholders: Vec<(String, usize)> = inserted_ids.iter().map(|id| (id.clone(), 0)).collect();
                                if !map.splice(first, old_count, &removed_ids, placeholders) {
                                    ok = false;
                                    break;
                                }
                                dirty_ids.extend(inserted_ids);
                            }
                        }
                    }
                    if ok && map.ids.len() == doc.paragraphs.len() {
                        if let Some((pid, ..)) = &old_key.3 {
                            dirty_ids.insert(pid.clone());
                        }
                        if let Some((pid, ..)) = &key.3 {
                            dirty_ids.insert(pid.clone());
                        }
                        let mut changed: Vec<usize> = dirty_ids.iter().filter_map(|id| map.index.get(id).copied()).collect();
                        changed.sort_unstable();
                        changed.dedup();
                        let updates: Vec<(usize, usize)> = changed
                            .into_iter()
                            .filter_map(|i| doc.paragraphs.get(i).map(|p| (i, self.display_utf16_len(p))))
                            .collect();
                        map.update_lengths(key.clone(), text_seq, &updates)
                    } else {
                        false
                    }
                } else {
                    false
                };
                if !updated {
                    let paragraphs = doc.paragraphs.iter().map(|p| (p.id.clone(), self.display_utf16_len(p)));
                    *map = WordMap::build(key, structure_gen, text_seq, paragraphs);
                }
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
                out.extend(item.selection_rects(text::utf16_range_to_utf8(&shown, part)));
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
            let (start, line_height) = item.caret(position.offset);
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
        WordMap::build((0, 0, false, None), 1, 0, [("a".to_string(), 5), ("b".to_string(), 0), ("c".to_string(), 3)])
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

    #[test]
    fn incremental_length_updates_match_full_rebuild() {
        let mut m = map();
        assert!(m.update_lengths((1, 0, false, None), 1, &[(0, 8)]));
        assert_eq!(
            m,
            WordMap::build((1, 0, false, None), 1, 1, [("a".to_string(), 8), ("b".to_string(), 0), ("c".to_string(), 3)])
        );
        assert!(m.update_lengths((2, 0, false, None), 2, &[(2, 1), (1, 4)]));
        assert_eq!(
            m,
            WordMap::build((2, 0, false, None), 1, 2, [("a".to_string(), 8), ("b".to_string(), 4), ("c".to_string(), 1)])
        );
        assert!(m.update_lengths((3, 0, false, None), 3, &[(0, 0), (1, 0), (2, 0)]));
        assert_eq!(
            m,
            WordMap::build((3, 0, false, None), 1, 3, [("a".to_string(), 0), ("b".to_string(), 0), ("c".to_string(), 0)])
        );
        assert!(!m.update_lengths((4, 0, false, None), 4, &[(99, 1)]));
    }

    #[test]
    fn incremental_splice_updates_match_full_rebuild() {
        let mut m = map();
        // Split paragraph "a" into "a" (2) and "a2" (3).
        assert!(m.splice(0, 1, &["a".to_string()], [("a".to_string(), 2), ("a2".to_string(), 3)]));
        assert!(m.update_lengths((1, 0, false, None), 1, &[]));
        assert_eq!(
            m,
            WordMap::build(
                (1, 0, false, None),
                1,
                1,
                [("a".to_string(), 2), ("a2".to_string(), 3), ("b".to_string(), 0), ("c".to_string(), 3)],
            )
        );
        // Join "a2" and "b" into "a2" (7).
        assert!(m.splice(1, 2, &["a2".to_string(), "b".to_string()], [("a2".to_string(), 7)]));
        assert!(m.update_lengths((2, 0, false, None), 2, &[]));
        assert_eq!(
            m,
            WordMap::build((2, 0, false, None), 1, 2, [("a".to_string(), 2), ("a2".to_string(), 7), ("c".to_string(), 3)])
        );
        // Cross-paragraph delete collapsing all 3 into 1.
        assert!(m.splice(0, 3, &["a".to_string(), "a2".to_string(), "c".to_string()], [("a".to_string(), 4)]));
        assert!(m.update_lengths((3, 0, false, None), 3, &[]));
        assert_eq!(m, WordMap::build((3, 0, false, None), 1, 3, [("a".to_string(), 4)]));
    }
}
