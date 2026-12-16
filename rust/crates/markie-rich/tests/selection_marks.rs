//! The toolbar's state for a selection reads the leaves in place, a run of
//! equally marked text at a time, and stops once nothing can change (⌘A in
//! a 900 KB document cost about 100 ms a frame when it built every leaf's
//! units). These check it against that unit-by-unit reading, for random
//! selections over documents with every kind of mark, atom and block.

use markie_rich::editor::{Editor, Pos};
use markie_rich::edit::Unit;
use markie_rich::model::Marks;

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        if n == 0 { 0 } else { (self.0 % n as u64) as usize }
    }
}

const DOCS: &[&str] = &[
    "# Title **bold** and *italic*\n\nPlain then **bold [link](https://a.example) more** and ~~gone~~ text.\n\n\
     - item one with `code`\n- item **two**\n  - nested <u>under</u> line\n\n> quoted **all bold**\n\n\
     ```rust\nfn main() {}\n```\n\n$$\nx^2\n$$\n\n| a | **b** |\n| --- | --- |\n| [l](https://b.example) | 2 |\n\n\
     Math $e^{i\\pi}$ inline and a hard  \nbreak here.\n\n![pic](p.png)\n\n---\n\n<div>raw</div>\n\nlast\n",
    "**all bold [and linked](https://c.example)**\n\n**still bold**\n\n**[linked](https://c.example) bold**\n",
    "[same](https://d.example) [same](https://d.example)\n\n[other](https://e.example)\n",
    "<mark>hi</mark> <mark>there</mark> <span style=\"color: red\">red</span> <span style=\"color: red\">too</span>\n\n\
     <mark data-color=\"#ff0\">yellow</mark>\n",
    "$a$ starts with math, then **bold**\n\n$b$\n",
    "Text with a note.[^1]\n\n[^1]: the note\n",
    "",
];

/// The toolbar's marks for the selection as they were read before: every
/// leaf's units built, one pass per mark.
fn by_units(ed: &Editor) -> Marks {
    let spans: Vec<(Pos, usize, usize)> =
        ed.selected_spans().into_iter().filter(|(p, _, _)| ed.kind(*p).is_some_and(|k| k.is_rich())).collect();
    let all = |f: &dyn Fn(&Marks) -> bool| {
        let mut any = false;
        for (p, a, b) in &spans {
            for u in &ed.units(p.block, p.leaf)[*a..*b] {
                if let Unit::Char(_, m) = u {
                    any = true;
                    if !f(m) {
                        return false;
                    }
                }
            }
        }
        any
    };
    let mut first = Marks::default();
    if let Some((p, a, _)) = spans.iter().find(|(_, a, b)| a < b) {
        if let Some(Unit::Char(_, m)) = ed.units(p.block, p.leaf).get(*a) {
            first = m.clone();
        }
    }
    Marks {
        bold: all(&|m| m.bold),
        italic: all(&|m| m.italic),
        strike: all(&|m| m.strike),
        underline: all(&|m| m.underline),
        code: all(&|m| m.code),
        link: first.link.clone().filter(|l| all(&|m| m.link.as_ref() == Some(l))),
        highlight: first.highlight.clone().filter(|h| all(&|m| m.highlight.as_ref() == Some(h))),
        text_style: first.text_style.clone(),
    }
}

fn random_pos(ed: &Editor, r: &mut Rng) -> Pos {
    let b = r.below(ed.block_count());
    let l = r.below(ed.leaves_of(b).len());
    Pos::new(b, l, r.below(ed.leaf_len(b, l) + 1))
}

#[test]
fn leaf_len_counts_the_units() {
    for md in DOCS {
        let ed = Editor::parse(md);
        for b in 0..ed.block_count() {
            for l in 0..ed.leaves_of(b).len() {
                let want = if ed.kind(Pos::new(b, l, 0)) == Some(markie_rich::editor::LeafKind::Atom) { 1 } else { ed.units(b, l).len() };
                assert_eq!(ed.leaf_len(b, l), want, "block {b} leaf {l} of {md:?}");
            }
        }
    }
}

#[test]
fn toolbar_marks_match_a_unit_by_unit_reading() {
    let mut r = Rng(0x9e37_79b9_7f4a_7c15);
    let mut compared = 0;
    for md in DOCS {
        let mut ed = Editor::parse(md);
        let mut cases = vec![None];
        cases.extend((0..1500).map(|_| Some((random_pos(&ed, &mut r), random_pos(&ed, &mut r)))));
        for case in cases {
            match case {
                None => ed.select_all(),
                Some((a, h)) => ed.set_selection(a, h),
            }
            if !ed.has_selection() {
                continue;
            }
            let t = ed.toolbar();
            let m = by_units(&ed);
            let got = (t.bold, t.italic, t.strike, t.underline, t.code, t.link.clone());
            let want = (m.bold, m.italic, m.strike, m.underline, m.code, m.link.clone().map(|l| l.href));
            assert_eq!(got, want, "{:?}..{:?} in {md:?}", ed.anchor, ed.head);
            let ts = m.text_style.unwrap_or_default();
            assert_eq!(t.highlight, m.highlight.map(|h| h.color.filter(|c| !c.is_empty())), "{:?}..{:?} in {md:?}", ed.anchor, ed.head);
            assert_eq!(t.color, ts.color.filter(|c| !c.is_empty()), "{:?}..{:?} in {md:?}", ed.anchor, ed.head);
            assert_eq!(t.font_size, ts.font_size.filter(|c| !c.is_empty()));
            compared += 1;
        }
    }
    assert!(compared > 5000, "only {compared} selections compared");
}
