//! The parts of a Word body Markie shows and keeps but does not edit: a text
//! box, a footnote mark, a nested table, a table of contents (ENG-9625).
//!
//! `open_docx` finds them once. Each is the smallest unit the editor can work
//! around: one child of a paragraph (a run, a content control), a whole
//! paragraph, a block in a table cell, a whole table, or a block of the body.
//! From then on `State::locks` carries their byte ranges through every edit:
//!
//! - `editable_root` is the body without them, which is what every strict
//!   reader and every after-edit check sees.
//! - `Locks::touched_by` is asked of every source patch, so no edit can change
//!   a locked byte.
//!
//! A problem that belongs to no such part (a damaged body, unpaired fields)
//! still opens the whole file read-only.

use super::edit::{any_word, is_word, own, val, word_child};
use super::{State, VML};
use crate::error::Result;
use crate::model::LockedContent;
use crate::xml::{XmlElement, parse_xml, xml_descendants};

/// Byte ranges of locked elements in the main part, in order and apart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Locks(Vec<(usize, usize)>);

impl Locks {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(crate) fn ranges(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.0.iter().copied()
    }
    /// The last range that starts at or before `offset`.
    fn before(&self, offset: usize) -> Option<(usize, usize)> {
        self.0[..self.0.partition_point(|(start, _)| *start <= offset)].last().copied()
    }
    /// Whether the element starting at `offset` is locked, or lies in a locked one.
    pub(crate) fn holds(&self, offset: usize) -> bool {
        self.before(offset).is_some_and(|(_, end)| offset < end)
    }
    fn starts_at(&self, offset: usize) -> bool {
        self.before(offset).is_some_and(|(start, _)| start == offset)
    }
    /// Whether a locked element lies in `start..end`.
    pub(crate) fn any_in(&self, start: usize, end: usize) -> bool {
        self.0.get(self.0.partition_point(|(s, _)| *s < start)).is_some_and(|(s, _)| *s < end)
    }
    /// Whether replacing `start..end` would change a locked byte, or put
    /// something inside a locked element.
    pub(crate) fn touched_by(&self, start: usize, end: usize) -> bool {
        if start == end {
            return self.before(start).is_some_and(|(s, e)| s < start && start < e);
        }
        self.holds(start) || self.any_in(start, end)
    }
    /// Adds an element, which takes the place of any locked inside it.
    fn add(&mut self, start: usize, end: usize) -> bool {
        if self.holds(start) {
            return false;
        }
        self.0.retain(|(s, _)| *s < start || *s >= end);
        let at = self.0.partition_point(|(s, _)| *s < start);
        self.0.insert(at, (start, end));
        true
    }
    /// The ranges after `patches` (start, end, new length), which are in
    /// order and touch none of them.
    pub(crate) fn shifted(&self, patches: impl IntoIterator<Item = (usize, usize, usize)>) -> Locks {
        let mut patches = patches.into_iter().peekable();
        let mut shift = 0isize;
        Locks(
            self.0
                .iter()
                .map(|&(start, end)| {
                    while let Some((from, to, len)) = patches.next_if(|p| p.1 <= start) {
                        shift += len as isize - (to - from) as isize;
                    }
                    ((start as isize + shift) as usize, (end as isize + shift) as usize)
                })
                .collect(),
        )
    }
}

/// The main part without its locked elements. A locked paragraph stays as an
/// empty one, so the body or cell that holds it keeps its shape.
pub(crate) fn editable_root(state: &State) -> Result<XmlElement> {
    let mut root = parse_xml(&state.source)?;
    prune(&mut root, &state.locks);
    Ok(root)
}

pub(crate) fn prune(node: &mut XmlElement, locks: &Locks) {
    if !locks.any_in(node.start, node.end) {
        return;
    }
    node.children.retain(|c| is_word(c, "p") || !locks.starts_at(c.start));
    for child in &mut node.children {
        if locks.starts_at(child.start) {
            child.children.clear();
            child.attributes.clear();
            child.text.clear();
        } else {
            prune(child, locks);
        }
    }
}

/// Elements from the root down to the one that starts at `start`.
fn path_to(root: &XmlElement, start: usize) -> Vec<&XmlElement> {
    let mut path = vec![root];
    while let Some(node) = path.last().copied().filter(|n| n.start != start) {
        let next = node.children[..node.children.partition_point(|c| c.start <= start)].last().filter(|c| start < c.end);
        let Some(next) = next else { break };
        path.push(next);
    }
    path
}

/// The unit to lock for an unsupported element, or `None` when the problem
/// is the body's own.
fn unit_for(root: &XmlElement, start: usize) -> Option<&XmlElement> {
    let path = path_to(root, start);
    let body = *path.get(1)?;
    if !is_word(body, "body") {
        // Beside the body: the page's background.
        return Some(body);
    }
    let mut at = 2;
    loop {
        let node = *path.get(at)?;
        if is_word(node, "p") {
            // A paragraph's own properties lock the paragraph.
            return Some(path.get(at + 1).copied().filter(|c| !is_word(c, "pPr")).unwrap_or(node));
        }
        if is_word(node, "tbl") {
            let in_cell = path.get(at + 3).filter(|c| is_word(path[at + 1], "tr") && is_word(path[at + 2], "tc") && !is_word(c, "tcPr"));
            match in_cell {
                Some(c) if is_word(c, "p") => at += 3,
                Some(c) => return Some(c),
                None => return Some(node),
            }
            continue;
        }
        // The last section's page setup is the document's.
        return (!is_word(node, "sectPr")).then_some(node);
    }
}

/// What a locked element holds, in the words the view names it with. `None`
/// for one that shows nothing, like a page color or a stray bookmark.
fn content_of(node: &XmlElement) -> Option<LockedContent> {
    let all = xml_descendants(node);
    let word = |names: &[&str]| all.iter().any(|n| any_word(n) && names.contains(&n.local_name.as_str()));
    let uri = |part: &str| all.iter().any(|n| n.local_name == "graphicData" && n.plain("uri").is_some_and(|u| u.contains(part)));
    if is_word(node, "sdt") || is_word(node, "p") {
        let gallery = all.iter().find(|n| is_word(n, "docPartGallery")).and_then(|n| val(Some(n)));
        match gallery {
            Some("Table of Contents") => return Some(LockedContent::TableOfContents),
            Some("Cover Pages") => return Some(LockedContent::CoverPage),
            _ => {}
        }
    }
    let kind = if word(&["txbxContent"]) {
        LockedContent::TextBox
    } else if uri("/chart") {
        LockedContent::Chart
    } else if uri("/diagram") {
        LockedContent::Diagram
    } else if word(&["object"]) {
        LockedContent::EmbeddedObject
    } else if uri("wordprocessingShape") || uri("wordprocessingGroup") || uri("wordprocessingCanvas") || all.iter().any(|n| n.namespace == VML && n.local_name != "imagedata" && n.local_name != "shapetype") && !all.iter().any(|n| n.namespace == VML && n.local_name == "imagedata") {
        LockedContent::Shape
    } else if word(&["drawing", "pict"]) {
        LockedContent::Picture
    } else if word(&["footnoteReference", "endnoteReference"]) {
        LockedContent::Note
    } else if is_word(node, "tbl") {
        LockedContent::Table
    } else if all.iter().any(|n| n.local_name == "oMath" || n.local_name == "oMathPara") {
        LockedContent::Equation
    } else if word(&["vanish", "specVanish"]) {
        LockedContent::HiddenText
    } else if word(&["ins", "del", "moveFrom", "moveTo", "pPrChange", "rPrChange", "sectPrChange"]) {
        LockedContent::TrackedChange
    } else if is_word(node, "p") || word(&["t", "tab", "br", "cr", "sym", "noBreakHyphen", "softHyphen"]) {
        LockedContent::Other
    } else {
        return None;
    };
    Some(kind)
}

/// Finds what to lock and sets `State::locks` and `State::locked_content`.
/// Each round locks what the strict readers and the markup check refuse in
/// what is still editable; one lock can uncover another, so it repeats until
/// nothing new turns up. What is left after that is the whole file's problem,
/// which `open_docx` reports.
pub(crate) fn find_locks(state: &mut State) -> Result<()> {
    /// Rounds before giving up. Real files take two or three.
    const ROUNDS: usize = 8;
    let root = parse_xml(&state.source)?;
    for _ in 0..ROUNDS {
        let mut refused: Vec<usize> = super::inspect_docx_hyperlinks(state)?.refused;
        refused.extend(super::inspect_docx_page_breaks(state)?.refused);
        refused.extend(super::inspect_docx_images(state)?.refused);
        let shown = editable_root(state)?;
        // The picture reader has judged every drawing, one by one. A picture
        // it took stays editable beside one it refused.
        let mut safe = super::safe_horizontal_rules(&shown);
        safe.extend(xml_descendants(&shown).into_iter().filter(|n| is_word(n, "drawing")).map(|n| n.start));
        refused.extend(super::markup_problems(&shown, &safe).into_iter().map(|(start, _)| start));
        refused.extend(super::unresolved_numbering(state, &shown)?);
        refused.sort_unstable();
        refused.dedup();
        let mut locks = (*state.locks).clone();
        let mut grew = false;
        for start in refused {
            if let Some(unit) = unit_for(&root, start) {
                grew |= locks.add(unit.start, unit.end);
            }
        }
        if !grew {
            break;
        }
        state.locks = locks.into();
    }
    let mut content = Vec::new();
    for node in xml_descendants(&root).into_iter().filter(|n| state.locks.starts_at(n.start)) {
        if let Some(kind) = content_of(node).filter(|k| !content.contains(k)) {
            content.push(kind);
        }
    }
    content.sort_unstable();
    state.locked_content = content.into();
    Ok(())
}

/// Whether a `w:numPr` turns its style's numbering off (`w:numId` 0).
pub(crate) fn no_list(num_pr: &XmlElement) -> bool {
    own(word_child(Some(num_pr), "numId"), "val") == Some("0")
}

#[cfg(test)]
mod tests {
    use super::Locks;

    fn locks(ranges: &[(usize, usize)]) -> Locks {
        let mut out = Locks::default();
        for (a, b) in ranges {
            out.add(*a, *b);
        }
        out
    }

    #[test]
    fn a_patch_may_sit_against_a_lock_but_not_in_it() {
        let l = locks(&[(10, 20), (30, 40)]);
        for (a, b) in [(0, 10), (20, 30), (10, 10), (20, 20), (40, 50), (25, 25)] {
            assert!(!l.touched_by(a, b), "{a}..{b}");
        }
        for (a, b) in [(0, 11), (19, 21), (5, 50), (12, 12), (12, 15), (10, 20), (39, 41)] {
            assert!(l.touched_by(a, b), "{a}..{b}");
        }
    }

    #[test]
    fn an_outer_lock_replaces_the_ones_inside_it() {
        let mut l = locks(&[(10, 20), (30, 40)]);
        assert!(!l.add(12, 14));
        assert!(l.add(5, 25));
        assert_eq!(l, locks(&[(5, 25), (30, 40)]));
        assert!(l.holds(5) && l.holds(24) && !l.holds(25) && !l.holds(29));
        assert!(l.any_in(25, 31) && !l.any_in(25, 30));
    }

    #[test]
    fn locks_move_with_the_edits_before_them() {
        let l = locks(&[(10, 20), (30, 40), (50, 60)]);
        assert_eq!(l.shifted([(0, 4, 1), (20, 20, 7), (41, 49, 0)]), locks(&[(7, 17), (34, 44), (46, 56)]));
    }
}
