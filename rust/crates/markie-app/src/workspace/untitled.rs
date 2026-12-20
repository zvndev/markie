//! Unsaved, untitled documents, as Electron's `handleNewFile` makes them:
//! a buffer with no file behind it. Autosave keeps it in the draft journal
//! (Electron's `draftSave({ path: null })`), ⌘S asks where to put it (Save
//! As), and leaving it for another document journals it without a dialog,
//! as `useSaveGuard().settle()` does. "Make Interactive" opens the open
//! Markdown's text as one of these, as an unsaved `.wd`.

use std::path::{Path, PathBuf};

use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

use markie_core::document;
use markie_core::drafts::Drafts;
use markie_core::formats::{FormatKind, TextEncoding, kind_for_extension};

use super::{DocKind, Mode, OpenDoc, Workspace};

/// `"Trip notes.md"` becomes `"Trip notes.wd"`; an untitled document
/// becomes `"Untitled.wd"` (page.tsx `interactiveCopyName`).
pub(super) fn interactive_copy_name(name: Option<&str>) -> String {
    let name = name.unwrap_or("");
    let lower = name.to_ascii_lowercase();
    let stem = [".markdown", ".mdx", ".md"]
        .iter()
        .find(|ext| lower.ends_with(*ext))
        .map_or(name, |ext| &name[..name.len() - ext.len()])
        .trim();
    format!("{}.wd", if stem.is_empty() { "Untitled" } else { stem })
}

/// The name an untitled buffer of this extension shows and suggests in Save As.
pub(super) fn untitled_name(ext: &str) -> String {
    format!("Untitled.{ext}")
}

/// Can Make Interactive turn this document into a `.wd`? Markdown only:
/// Electron leaves plain text and CSV out.
pub(super) fn can_make_interactive(format: FormatKind, large: bool) -> bool {
    format == FormatKind::Markdown && !large
}

impl Workspace {
    pub(super) fn is_untitled(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.untitled)
    }

    /// Before another document replaces this one. A file saves as before; an
    /// untitled buffer goes to the journal, the only copy there will be.
    pub(super) fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if matches!(self.doc.as_ref().map(|d| &d.kind), Some(DocKind::Office(_))) {
            if !self.office_can_leave(window, cx) { return false; }
            if self.is_untitled() {
                self.refresh_pending_office();
            }
            return true;
        }
        if self.document_failure.is_some() { return true; }
        // An edit still inside its settle delay: make `dirty` exact first.
        self.settle_edit_now(cx);
        if self.is_untitled() {
            if self.dirty {
                let text = self.current_text(cx);
                if let Err(error) = self.drafts.save(None, &text) {
                    window.push_notification(format!("Draft kept open. Use Save As or try again: {error}"), cx);
                    return false;
                }
            }
            return true;
        }
        if self.dirty {
            self.save(window, cx);
        }
        // The next document must not open while this one is still writing.
        self.wait_for_save(cx);
        !self.dirty
    }

    /// Open `text` as an unsaved document called `name`.
    pub(super) fn open_untitled(&mut self, name: String, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_untitled_with_baseline(name, text, false, window, cx);
    }

    pub(super) fn open_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_untitled_with_baseline(untitled_name("md"), super::first_run::WELCOME_DOC.into(), true, window, cx);
    }

    fn open_untitled_with_baseline(&mut self, name: String, text: String, clean: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.nav_capture(cx);
        self.invalidate_import();
        if !self.settle(window, cx) { return; }
        self.leave_page_for_document();
        self.document_failure = None;
        self.doc_notes.clear();
        let ext = Path::new(&name).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        let format = kind_for_extension(&ext);
        // A .wd source is a plain textarea too.
        let csv = format == FormatKind::Csv;
        let literal = format != FormatKind::Markdown;
        let editor_text = if csv { markie_core::csv_table::plain_editor_text(&text) } else { text.clone() };
        if csv {
            self.csv_text_base = text.clone();
            self.csv.update(cx, |table, cx| table.open(&text, Some(&name), cx));
        }
        self.editor.update(cx, |state, cx| {
            state.set_highlighter(if literal { "text" } else { format.editor_language() }, cx);
            state.set_line_number(!literal, window, cx);
            state.set_folding(!literal, window, cx);
            state.set_value(editor_text, window, cx);
        });
        if let Some(old) = &self.doc {
            if !old.untitled {
                self.disk.forget(&old.path);
            }
        }
        self.doc = Some(OpenDoc {
            path: PathBuf::from(&name),
            format,
            large: false,
            kind: DocKind::Text { encoding: TextEncoding::Utf8, bom: false, saved: if clean { text.clone() } else { String::new() } },
            untitled: true,
        });
        if csv {
            self.mode = Mode::View;
        } else if literal {
            self.mode = Mode::Source;
        } else {
            // A new Markdown document starts in the mode last chosen for Markdown.
            self.mode = if super::mode_allowed(format, false, self.markdown_mode) { self.markdown_mode } else { Mode::View };
        }
        self.split_source_latest = false;
        self.split_echo = None;
        self.set_preview(&text, format, cx);
        self.update_stats(&text, cx);
        self.dirty = !clean && !text.is_empty();
        self.autosave.cancel();
        self.disk_conflict = None;
        self.disk_missing = false;
        self.viewing_version = None;
        if self.dirty {
            let _ = self.drafts.save(None, &text);
        }
        // A new blank document takes the keyboard. One with text in it (the
        // welcome, a copy) opens as `open_path` opens a file: on iPad without
        // the keyboard unless a hardware one is connected.
        let keys = text.is_empty() || self.opens_with_keyboard();
        if self.csv_table_active() {
            self.focus_csv(window, cx);
        } else if self.mode == Mode::Source {
            self.focus_editor(window, cx);
        } else if self.rich_active() {
            self.load_rich(&text, cx);
            self.focus_rich(window, cx);
        }
        if keys {
            self.open_with_keyboard(window);
        } else {
            self.open_without_keyboard(window);
        }
        window.set_window_title(&name);
        self.collab_on_open(cx);
        cx.notify();
    }

    /// ⌘S on an untitled buffer: Save As, then the written file is the open
    /// document, and the journal entry is spent.
    pub(super) fn save_untitled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_as(window, cx);
    }

    /// File > Save As… (⇧⌘S), Electron's `handleSaveAs`: what is on screen
    /// goes to a file the person picks, and that file becomes the open
    /// document. A `.csv` target keeps the first table as CSV. A Word, RTF or
    /// ODT document is written by its engine to the new path
    /// (`documentShell.save(true)`). Anything else saves a copy.
    pub(super) fn save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = &self.doc else { return };
        let untitled = doc.untitled;
        if let DocKind::Office(office) = &doc.kind {
            return self.save_as_office(doc.path.clone(), doc.format, office.view.clone(), window, cx);
        }
        let name = if untitled {
            doc.path.to_string_lossy().into_owned()
        } else {
            doc.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "untitled.md".into())
        };
        let dir = self.default_dir();
        let Some(origin) = TextSaveOrigin::capture(doc, self.import_epoch, self.edit_generation) else {
            return self.save_a_copy(window, cx);
        };
        let text = self.current_text(cx);
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(target))) = rx.await else { return };
            let current = |workspace: &Workspace| {
                !workspace.workspace_page_open() && workspace.document_failure.is_none()
                    && workspace.doc.as_ref().is_some_and(|doc| origin.is_current(doc, workspace.import_epoch, workspace.edit_generation))
            };
            let prepared = super::csv_doc::prepare_save_as(&text, origin.format, &name, &target.to_string_lossy());
            let (output, warning) = match prepared {
                Ok(result) => result,
                Err(message) => {
                    let _ = this.update_in(cx, |_, window, cx| window.push_notification(message, cx));
                    return;
                }
            };
            if let Some(warning) = warning {
                let Ok(Some(answer)) = this.update_in(cx, |this, window, cx| {
                    current(this).then(|| window.prompt(PromptLevel::Warning, "Convert this document?", Some(&warning), &["Convert and Save", "Cancel"], cx))
                }) else { return };
                if !matches!(answer.await, Ok(0)) { return; }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                // Recheck after both the picker and any conversion confirmation.
                if !current(this) || this.current_text(cx) != text {
                    window.push_notification("The document changed. Choose Save As again to save the current version.", cx);
                    return;
                }
                if !untitled && (target == origin.path || std::fs::canonicalize(&target).is_ok_and(|path| std::fs::canonicalize(&origin.path).as_ref().ok() == Some(&path))) {
                    return this.save(window, cx);
                }
                this.settle_edit_now(cx);
                this.wait_for_save(cx);
                if let Err(error) = origin.write(&target, &output) {
                    window.push_notification(format!("Markie could not save: {error:#}"), cx);
                    return;
                }
                if untitled {
                    let _ = this.drafts.discard(&Drafts::key_for(None));
                    this.nav_saved_untitled(&target);
                }
                this.autosave.cancel();
                this.dirty = false;
                this.open_path(&target, window, cx);
                this.rescan(cx);
            });
        })
        .detach();
    }

    /// File > Make Interactive: the Markdown on screen as an unsaved `.wd`.
    /// The Markdown file is never written.
    pub(super) fn make_interactive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = &self.doc else { return };
        if !can_make_interactive(doc.format, doc.large) || !matches!(doc.kind, DocKind::Text { .. }) {
            return;
        }
        let name = doc.path.file_name().map(|n| n.to_string_lossy().into_owned());
        let text = self.current_text(cx);
        let copy = interactive_copy_name(name.as_deref());
        self.open_untitled(copy, text, window, cx);
    }

    /// The untitled journal entry, when this launch opened nothing else.
    pub(super) fn untitled_draft_pending(&self) -> bool {
        self.recovered.iter().any(|d| d.meta.path.is_none())
    }
}

/// The text editor entity is reused on navigation, including when an
/// untitled document is replaced with another of the same name.
#[derive(PartialEq)]
struct TextSaveOrigin {
    path: PathBuf,
    format: FormatKind,
    untitled: bool,
    epoch: u64,
    generation: u64,
    encoding: TextEncoding,
    bom: bool,
}

impl TextSaveOrigin {
    fn capture(doc: &OpenDoc, epoch: u64, generation: u64) -> Option<Self> {
        let DocKind::Text { encoding, bom, .. } = doc.kind else { return None };
        Some(Self { path: doc.path.clone(), format: doc.format, untitled: doc.untitled, epoch, generation, encoding, bom })
    }

    fn is_current(&self, doc: &OpenDoc, epoch: u64, generation: u64) -> bool {
        Self::capture(doc, epoch, generation).as_ref() == Some(self)
    }

    fn write(&self, target: &Path, output: &str) -> anyhow::Result<()> {
        document::save_text(target, output, self.encoding, self.bom)
    }
}

#[cfg(test)]
mod tests {
    use super::{can_make_interactive, interactive_copy_name, untitled_name};
    use markie_core::formats::FormatKind;

    #[test]
    fn save_as_binds_the_document_revision_and_preserves_utf16() {
        use super::{DocKind, OpenDoc, TextEncoding, TextSaveOrigin};
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("new.txt");
        let text = "猫😺\r\nsecond\r\n";
        for encoding in [TextEncoding::Utf16Le, TextEncoding::Utf16Be] {
            let mut doc = OpenDoc {
                path: dir.path().join("source.txt"), format: FormatKind::Text, large: false, untitled: false,
                kind: DocKind::Text { encoding, bom: true, saved: text.into() },
            };
            let origin = TextSaveOrigin::capture(&doc, 1, 2).unwrap();
            assert!(origin.is_current(&doc, 1, 2));
            assert!(!origin.is_current(&doc, 2, 2));
            assert!(!origin.is_current(&doc, 1, 3));
            origin.write(&target, text).unwrap();
            let bytes = std::fs::read(&target).unwrap();
            assert_eq!(bytes, markie_core::formats::encode_text(text, encoding, true).unwrap());
            assert_eq!(markie_core::formats::decode_text(&bytes).unwrap().text, text);
            doc.path = target.clone();
            assert!(!origin.is_current(&doc, 1, 2));
        }
    }

    #[test]
    fn interactive_copy_takes_the_markdown_name() {
        assert_eq!(interactive_copy_name(Some("Trip notes.md")), "Trip notes.wd");
        assert_eq!(interactive_copy_name(Some("a.markdown")), "a.wd");
        assert_eq!(interactive_copy_name(Some("b.MDX")), "b.wd");
        assert_eq!(interactive_copy_name(Some("Untitled.md")), "Untitled.wd");
        assert_eq!(interactive_copy_name(Some(".md")), "Untitled.wd");
        assert_eq!(interactive_copy_name(None), "Untitled.wd");
        assert_eq!(interactive_copy_name(Some("plain")), "plain.wd");
    }

    #[test]
    fn only_markdown_becomes_interactive() {
        assert!(can_make_interactive(FormatKind::Markdown, false));
        assert!(!can_make_interactive(FormatKind::Markdown, true));
        for f in [FormatKind::Text, FormatKind::Csv, FormatKind::Darkmown, FormatKind::Docx] {
            assert!(!can_make_interactive(f, false), "{f:?}");
        }
    }

    #[test]
    fn untitled_names() {
        assert_eq!(untitled_name("md"), "Untitled.md");
        assert_eq!(untitled_name("wd"), "Untitled.wd");
    }
}
