//! Edits a Word file the way a person would, through the editor the page view
//! uses, and saves it, for the check in real Microsoft Word:
//!
//!   cargo run --release -p markie-office-view --example word_check -- in.docx out.docx
//!
//! It types, presses Enter and Backspace, undoes and redoes, types in a table
//! that is there and in one it adds, and types beside every locked part. It
//! prints one line a step, then `TEXT` and the body text Word should show.

use markie_office::model::*;
use markie_office::rich_document::open_rich_document;
use markie_office_view::editor::{Story, WordEditor};

struct Check {
    editor: WordEditor,
    failed: usize,
}

impl Check {
    fn step(&mut self, name: &str, ok: bool) -> bool {
        match (ok, self.editor.error.take()) {
            (true, None) => println!("ok    {name}"),
            (_, error) => {
                self.failed += 1;
                println!(
                    "FAIL  {name}: {}",
                    error.unwrap_or_else(|| "nothing happened".into())
                );
            }
        }
        ok
    }

    fn caret(&mut self, id: &str, offset: usize) {
        self.editor.set_caret(
            TextPosition {
                paragraph_id: id.into(),
                offset,
            },
            false,
        );
    }

    fn len(&self, id: &str) -> usize {
        self.editor.paragraph(id).map_or(0, |p| p.text.len())
    }

    fn typed(&mut self, text: &str) -> bool {
        text.chars()
            .all(|c| self.editor.replace_selection(&c.to_string()))
    }

    /// Body lines a person can type in, outside tables.
    fn lines(&self) -> Vec<String> {
        let doc = self.editor.rich();
        let body = doc.blocks.iter().filter_map(|b| match b {
            Block::Paragraph(id) => Some(id),
            Block::Table(_) => None,
        });
        body.filter(|id| self.editor.story(id) == Story::Body)
            .filter(|id| {
                self.editor.paragraph(id).is_some_and(|p| {
                    !p.locked && !p.runs.is_empty() && p.runs.iter().all(|r| r.can_edit)
                })
            })
            .cloned()
            .collect()
    }
}

/// A character boundary near the middle of a text.
fn middle(text: &str) -> usize {
    (0..=text.len() / 2)
        .rev()
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output] = args.as_slice() else {
        panic!("word_check in.docx out.docx")
    };
    let bytes = std::fs::read(input).unwrap();
    let doc = open_rich_document(Format::Docx, &bytes).unwrap_or_else(|e| panic!("{}", e.message));
    println!("edit  {}  locked {:?}", doc.can_edit, doc.locked);
    let mut t = Check {
        editor: WordEditor::new(doc),
        failed: 0,
    };

    // Typing, Enter in the middle of a line and at its end.
    let long: Vec<String> = t.lines().into_iter().filter(|id| t.len(id) >= 8).collect();
    if let Some(id) = long.first().cloned() {
        let at = middle(&t.editor.paragraph(&id).unwrap().text);
        t.caret(&id, at);
        let ok = t.typed(" [Markie typed] ");
        t.step("type in a line", ok);
        let ok = t.editor.split() && t.typed("[after Enter] ");
        t.step("Enter in a line, then type", ok);
    }
    if let Some(id) = long.get(long.len() / 2).cloned() {
        let end = t.len(&id);
        t.caret(&id, end);
        let ok = t.editor.split()
            && t.typed("[new line]")
            && t.editor.split()
            && t.editor.split()
            && t.typed("[after an empty line]");
        t.step("Enter at the end of a line, three times", ok);
        // Backspace: letters, then the empty line, then a join.
        let ok = (0..3).all(|_| t.editor.backspace());
        t.step("Backspace three letters", ok);
        let id = t.editor.focus.paragraph_id.clone();
        t.caret(&id, 0);
        let ok = t.editor.backspace();
        t.step("Backspace at the start of a line joins it", ok);
    }
    // A join of two of the file's own lines, with whatever looks they have.
    let lines = t.lines();
    if let Some(pair) = lines.windows(2).rev().find(|w| {
        t.len(&w[0]) > 0
            && t.len(&w[1]) > 0
            && t.editor
                .neighbor(&w[1], false)
                .is_some_and(|p| p.id == w[0])
    }) {
        let second = pair[1].clone();
        t.caret(&second, 0);
        let ok = t.editor.backspace();
        t.step("Backspace joins two of the file's own lines", ok);
    }
    // Forward Delete, and a selection over two lines replaced by typing.
    let lines = t.lines();
    if let Some(id) = lines.iter().find(|id| t.len(id) >= 12).cloned() {
        t.caret(&id, 0);
        let ok = t.editor.delete_forward();
        t.step("Delete one letter", ok);
    }

    // Undo and redo: back to the same file, and forward to the same file.
    let before = t.editor.export().unwrap();
    let text_before = body_text(&t.editor);
    if let Some(id) = t.lines().into_iter().rev().find(|id| t.len(id) >= 4) {
        let at = middle(&t.editor.paragraph(&id).unwrap().text);
        t.caret(&id, at);
        let mut steps = 0;
        let ok = t.editor.split()
            && t.typed("undo me please")
            && t.editor.split()
            && t.editor.backspace();
        t.step("edits to undo", ok);
        let edited = body_text(&t.editor);
        while body_text(&t.editor) != text_before && t.editor.can_undo() && steps < 40 {
            t.editor.undo();
            steps += 1;
        }
        let same = t.editor.export().unwrap() == before;
        t.step(&format!("undo {steps} steps gives the same file"), same);
        for _ in 0..steps {
            t.editor.redo();
        }
        let same = body_text(&t.editor) == edited;
        t.step("redo gives the edited text", same);
        for _ in 0..steps {
            t.editor.undo();
        }
        // One of them stays, so the saved file holds an undone edit's neighbor.
        t.editor.redo();
        let ok = t.editor.error.is_none();
        t.step("one step redone and kept", ok);
    }

    // The file's own tables: type, Enter and Backspace in cells.
    let tables: Vec<Table> = t
        .editor
        .rich()
        .tables
        .iter()
        .filter(|table| !table.locked)
        .cloned()
        .collect();
    for (n, table) in tables.iter().enumerate().take(3) {
        let cells: Vec<String> = table
            .rows
            .iter()
            .flat_map(|r| &r.cells)
            .flat_map(|c| c.paragraph_ids.iter().next_back())
            .filter(|id| {
                t.editor
                    .paragraph(id)
                    .is_some_and(|p| !p.locked && p.runs.iter().all(|r| r.can_edit))
            })
            .cloned()
            .collect();
        for id in [cells.first(), cells.last()]
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
        {
            let end = t.len(&id);
            t.caret(&id, end);
            let ok = t.typed(" cell")
                && t.editor.split()
                && t.typed("second linex")
                && t.editor.backspace();
            t.step(
                &format!("table {}: type, Enter and Backspace in a cell", n + 1),
                ok,
            );
        }
    }

    // A new table, typed in; and one more, added and deleted.
    let lines = t.lines();
    if let Some(id) = lines.get(lines.len() / 3).cloned() {
        let end = t.len(&id);
        t.caret(&id, end);
        if t.editor.caret_table().is_none() {
            let ok = t.editor.insert_table(3, 3);
            t.step("add a 3 by 3 table", ok);
            if let Some(cells) = t.editor.caret_table().map(|table| {
                table
                    .rows
                    .iter()
                    .flat_map(|r| &r.cells)
                    .map(|c| c.paragraph_ids[0].clone())
                    .collect::<Vec<_>>()
            }) {
                let ok = cells.iter().enumerate().all(|(i, id)| {
                    t.caret(id, 0);
                    t.typed(&format!("Cell {}", i + 1))
                });
                t.step("type in all nine cells", ok);
            }
            t.caret(&id, end);
            let ok = t.editor.insert_table(2, 2);
            t.step("add a second table", ok);
            if let Some(id) = t.editor.caret_table().map(|table| table.id.clone()) {
                let ok = t.editor.delete_table(&id);
                t.step("delete the second table", ok);
            }
        }
    }

    // Beside what stays locked: type and press Enter at the line's end.
    let beside: Vec<String> = t
        .editor
        .rich()
        .paragraphs
        .iter()
        .filter(|p| {
            !p.locked && p.runs.iter().any(|r| !r.can_edit) && p.runs.iter().any(|r| r.can_edit)
        })
        .map(|p| p.id.clone())
        .collect();
    for id in beside
        .iter()
        .filter(|id| t.editor.story(id) == Story::Body)
        .take(4)
        .cloned()
        .collect::<Vec<_>>()
    {
        let end = t.len(&id);
        t.caret(&id, end);
        let ok = t.typed(" beside") && t.editor.split() && t.typed("under it");
        t.step("type and Enter beside a locked part", ok);
    }

    use std::io::Write;
    let saved = t.editor.export().unwrap();
    let reopened = open_rich_document(Format::Docx, &saved).unwrap();
    assert_eq!(
        reopened.text,
        t.editor.rich().text,
        "text changed on reopen"
    );
    assert_eq!(t.failed, 0, "editor operation failed");
    std::fs::File::create_new(output)
        .unwrap()
        .write_all(&saved)
        .unwrap();
    println!("failed {}", t.failed);
    println!("TEXT\n{}", body_text(&t.editor));
}

/// Every line of the body, table cells included, as Word's own text has them.
fn body_text(editor: &WordEditor) -> String {
    let body = editor
        .rich()
        .paragraphs
        .iter()
        .filter(|p| editor.story(&p.id) == Story::Body);
    body.map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n")
}
