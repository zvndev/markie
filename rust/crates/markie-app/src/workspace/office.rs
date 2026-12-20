//! Office documents in the workspace: DOCX, RTF and ODT in the native Word
//! page view, and DOC as extracted text with a TXT copy, like Electron.
//!
//! Save writes the engine's export, which is the original file's bytes when
//! nothing changed. Read-only documents are never written.
//!
//! Every read of a file's bytes goes through `read_guarded`: a damaged file
//! that makes a reader panic shows "Markie couldn’t open this file" in its
//! place (`render_open_failure`), the panic goes to the crash log, and every
//! other document and window carries on (ENG-9541).

use markie_editor::touch::TouchFit;
use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

use markie_core::formats::FormatKind;
use markie_core::save::SourceVersion;
use markie_office::error::{ErrorKind, OfficeError};
use markie_office::legacy_doc::{DocImportOptions, extract_legacy_doc_text_off_thread};
use markie_office::model::Format;
use markie_office::rich_document::{OfficeDocument, create_rich_document, open_rich_document};
use markie_office_view::editor::WordEditor;
use markie_office_view::{WordView, WordViewEvent};

use super::{DocKind, Mode, OpenDoc, Workspace};

pub(super) enum Source {
    /// DOCX, RTF or ODT, saved in its own format.
    Rich,
    /// A Word 97 file: read-only extracted text, offered as a TXT copy.
    LegacyDoc { text: Option<String>, warnings: Vec<String> },
}

pub(super) struct OfficeDoc {
    pub view: Entity<WordView>,
    pub source: Source,
    pub output_cache: std::cell::Cell<Option<super::export::OfficeOutput>>,
    baseline: Option<SourceVersion>,
    recovery_failed: bool,
    _subscription: Subscription,
}

impl OfficeDoc {
    pub fn is_dirty(&self, cx: &App) -> bool {
        matches!(self.source, Source::Rich) && self.view.read(cx).editor.is_dirty()
    }

    /// Focus the page on the next frame, after the window's own startup focus.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let handle = self.view.read(cx).focus_handle(cx);
        window.on_next_frame(move |window, cx| handle.focus(window, cx));
    }
}

pub(super) fn engine_format(format: FormatKind) -> Option<Format> {
    match format {
        FormatKind::Docx => Some(Format::Docx),
        FormatKind::Rtf => Some(Format::Rtf),
        FormatKind::Odt => Some(Format::Odt),
        _ => None,
    }
}

fn first_save_path(mut path: PathBuf, key: &Path, format: FormatKind) -> Option<PathBuf> {
    if path.extension().is_none() && let Some(ext) = key.extension() {
        path.set_extension(ext);
    }
    (markie_core::formats::classify(&path.to_string_lossy()) == format).then_some(path)
}

// A recovery offer can outlive a save or another edit in a second window.
// Never restore an obsolete offer or silently substitute an older revision.
fn offered_draft(store: &markie_core::office_recovery::RecoveryStore, path: &Path, revision: u64) -> Result<Vec<u8>, &'static str> {
    let changed = "This draft changed or was saved. Check the latest recovery offer.";
    let index = store.index(path).ok_or("The recovery history could not be read. Try again.")?;
    if index.exported_revision == Some(revision) || index.revisions.last().map(|r| r.revision) != Some(revision) {
        return Err(changed);
    }
    store.read(path, revision).ok_or("The recovery copy is missing or damaged. The current document was kept open.")
}

impl Workspace {
    /// A View menu Word item that no focused page took (the toolbar or the
    /// title bar had the click): it goes to the open Word document, as
    /// Electron's View menu reaches the document with or without focus.
    pub fn route_word_view_command(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(DocKind::Office(office)) = self.doc.as_ref().map(|d| &d.kind) {
            let view = office.view.clone();
            view.update(cx, |view, cx| view.view_command(id, window, cx));
        }
    }

    pub(super) fn on_document_details(&mut self, _: &crate::actions::DocumentDetails, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = &self.doc else { return };
        let Some(name) = doc.path.file_name() else { return };
        let mut detail = format!("{}\n{}", name.to_string_lossy(), doc.format.label());
        if let DocKind::Office(office) = &doc.kind {
            let editor = &office.view.read(cx).editor;
            if let Some(reason) = super::export::office_print_refusal(&office.source, editor.rich()) {
                detail.push_str(&format!("\n\nPrint and PDF unavailable: {reason}"));
            }
            for warning in &editor.rich().diagnostics {
                detail.push_str("\n");
                detail.push_str(&warning.message);
            }
        }
        let _ = window.prompt(PromptLevel::Info, "Document Details", Some(&detail), &["OK"], cx);
    }

    pub(super) fn open_untitled_office(&mut self, name: String, format: FormatKind, bytes: &[u8], window: &mut Window, cx: &mut Context<Self>) {
        let key = markie_core::paths::data_dir().join("unsaved-office")
            .join(format!("{}-{}", markie_core::clock::now_ms(), self.import_epoch.saturating_add(1)))
            .join(name);
        self.resume_untitled_office(key, format, bytes, window, cx);
    }

    fn resume_untitled_office(&mut self, key: PathBuf, format: FormatKind, bytes: &[u8], window: &mut Window, cx: &mut Context<Self>) {
        let Some(engine) = engine_format(format) else { return };
        // Fonts the reader cannot take out leave the document to open without
        // them, as `open` does.
        let read = read_document(format, engine, bytes).map(|document| (document, read_fonts_or_none(format, bytes)));
        let (document, fonts) = match read {
            Ok(read) => read,
            Err(failure) => {
                log_reader_crash(&failure);
                return window.push_notification(failure.notice(), cx);
            }
        };
        self.invalidate_import();
        if !self.settle(window, cx) { return; }
        if self.pending_office.as_ref().is_some_and(|(path, _)| path == &key) {
            self.pending_office = None;
        }
        self.leave_page_for_document();
        self.document_failure = None;
        let embedded = load_embedded_fonts(fonts, cx);
        let (view, subscription) = view_for(WordEditor::new(document), window, cx);
        view.update(cx, |v, _| v.embedded_fonts = embedded);
        let office = OfficeDoc { view, source: Source::Rich, baseline: None, recovery_failed: false, output_cache: Default::default(), _subscription: subscription };
        office.focus(window, cx);
        // The recovery key is not a document file.
        let name = key.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.doc = Some(OpenDoc { path: key, format, large: false, kind: DocKind::Office(office), untitled: true });
        self.mode = Mode::View;
        self.dirty = false;
        self.doc_notes.clear();
        self.words = 0;
        self.sections.clear();
        self.disk_missing = false;
        self.disk_conflict = None;
        self.autosave.cancel();
        self.viewing_version = None;
        self.collab_on_open(cx);
        window.set_window_title(&name);
        cx.notify();
    }

    pub(super) fn render_untitled_office_offer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (path, revision) = self.pending_office.as_ref()?;
        let (path, revision) = (path.clone(), *revision);
        Some(h_flex().gap_3().p_2()
            .child("Markie recovered unsaved changes to an Office document.")
            .child(Button::new("reopen-office-draft").small().label("Restore")
                .on_click(cx.listener(move |this, _, window, cx| {
                    match offered_draft(&this.recovery, &path, revision) {
                        Ok(bytes) => {
                            let format = markie_core::formats::classify(&path.to_string_lossy());
                            this.resume_untitled_office(path.clone(), format, &bytes, window, cx);
                        }
                        Err(error) => {
                            window.push_notification(error, cx);
                            if this.recovery.index(&path).is_some() {
                                this.refresh_pending_office();
                            }
                        }
                    }
                    cx.notify();
                })))
            .into_any_element())
    }

    pub(super) fn refresh_pending_office(&mut self) {
        self.pending_office = self.recovery.pending_untitled(&markie_core::paths::data_dir().join("unsaved-office"))
            .map(|(path, revision)| (path, revision.revision));
    }

    /// Capture the originating view, not whichever document is open when the
    /// picker returns. Save As always keeps the original file format.
    pub(super) fn save_as_office(&mut self, key: PathBuf, format: FormatKind, view: Entity<WordView>, window: &mut Window, cx: &mut Context<Self>) {
        let name = key.file_name().map(|n| n.to_string_lossy());
        let editor = &view.read(cx).editor;
        let submitted = (editor.structure_generation(), editor.generation());
        let rx = cx.prompt_for_new_path(&self.default_dir(), name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(OpenDoc { path: source, kind: DocKind::Office(office), untitled, .. }) = &this.doc else { return };
                if source != &key || office.view.entity_id() != view.entity_id() {
                    return;
                }
                let editor = &view.read(cx).editor;
                if (editor.structure_generation(), editor.generation()) != submitted || this.workspace_page_open() {
                    window.push_notification("The document changed. Choose Save As again to save the current version.", cx);
                    return;
                }
                let untitled = *untitled;
                let adding_extension = path.extension().is_none();
                let Some(path) = first_save_path(path, &key, format) else {
                    window.push_notification("Choose the original file type when saving this document.", cx);
                    return;
                };
                if adding_extension && path.try_exists().unwrap_or(true) {
                    window.push_notification("A file with that extension already exists. Choose its full name in Save As to replace it.", cx);
                    return;
                }
                if !untitled && (path == key || std::fs::canonicalize(&path).is_ok_and(|p| std::fs::canonicalize(&key).as_ref().ok() == Some(&p))) {
                    return this.save(window, cx);
                }
                let bytes = match &office.source {
                    Source::Rich => view.read(cx).editor.export(),
                    Source::LegacyDoc { .. } => SourceVersion::read(&key)
                        .map_err(|e| e.to_string())
                        .and_then(|(bytes, version)| {
                            if Some(&version) == office.baseline.as_ref() {
                                Ok(bytes)
                            } else {
                                Err("The source file changed. Reopen it before saving a copy.".into())
                            }
                        }),
                };
                let bytes = match bytes {
                    Ok(bytes) => bytes,
                    Err(error) => return window.push_notification(error, cx),
                };
                if let Err(error) = markie_core::save::atomic_write(&path, &bytes) {
                    window.push_notification(format!("Markie could not save: {error}"), cx);
                    return;
                }
                // A successful copy is durable. Do not require another recovery
                // write for the old location to let someone leave a full disk.
                view.update(cx, |view, _| view.editor.mark_saved());
                if untitled && this.keep_office_bytes(&key, format, &bytes, true).is_err() {
                    window.push_notification("File saved. The old recovery copy could not be marked saved.", cx);
                }
                this.open_path(&path, window, cx);
                this.rescan(cx);
            });
        }).detach();
    }
}

#[cfg(test)]
mod first_save_tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn a_stale_or_damaged_offer_cannot_replace_the_latest_untitled_edit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("unsaved-office");
        let path = root.join("session/Untitled.docx");
        let store = markie_core::office_recovery::RecoveryStore::new(dir.path());
        let mut editor = WordEditor::new(create_rich_document(Format::Docx, "First").unwrap());
        let first = store.put(&path, "docx", &editor.export().unwrap()).unwrap();
        assert!(editor.replace_selection("Latest "));
        let bytes = editor.export().unwrap();
        let latest = store.put(&path, "docx", &bytes).unwrap();
        assert!(offered_draft(&store, &path, first.revision).is_err());
        let bin = dir.path().join("document-recovery").join(markie_core::clock::slug_for(&path))
            .join(format!("{}.bin", latest.revision));
        std::fs::write(&bin, editor.rich().text.as_bytes()).unwrap();
        assert!(offered_draft(&store, &path, latest.revision).is_err());
        assert!(editor.is_dirty());
        store.put(&path, "docx", &bytes).unwrap();
        let restarted = markie_core::office_recovery::RecoveryStore::new(dir.path());
        let (key, revision) = restarted.pending_untitled(&root).unwrap();
        let restored = offered_draft(&restarted, &key, revision.revision).unwrap();
        assert_eq!(open_rich_document(Format::Docx, &restored).unwrap().text, editor.rich().text);
        restarted.mark_exported(&path, latest.revision).unwrap();
        assert!(offered_draft(&store, &path, latest.revision).is_err());
    }

    #[test]
    fn a_conflict_keeps_the_real_editor_dirty_and_the_other_writers_bytes_intact() {
        for (format, ext) in [(Format::Docx, "docx"), (Format::Rtf, "rtf"), (Format::Odt, "odt")] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(format!("sample.{ext}"));
            let mut editor = WordEditor::new(create_rich_document(format, "First").unwrap());
            std::fs::write(&path, editor.export().unwrap()).unwrap();
            let (_, mut baseline) = SourceVersion::read(&path).unwrap();
            assert!(editor.replace_selection("My "));
            let saved = write_editor(&mut editor, &mut baseline, &path).unwrap();
            assert!(!editor.is_dirty());
            assert_eq!(open_rich_document(format, &saved).unwrap().text, editor.rich().text);
            let other = WordEditor::new(create_rich_document(format, "Their revision").unwrap()).export().unwrap();
            std::fs::write(&path, &other).unwrap();
            assert!(editor.replace_selection("Later "));
            assert!(write_editor(&mut editor, &mut baseline, &path).is_err());
            assert!(editor.is_dirty());
            assert_eq!(std::fs::read(&path).unwrap(), other);
            assert_eq!(open_rich_document(format, &editor.export().unwrap()).unwrap().text, editor.rich().text);
        }
    }

    #[test]
    fn unsaved_office_session_only_saves_to_its_original_format() {
        for (key, format) in [("Untitled.docx", FormatKind::Docx), ("Untitled.rtf", FormatKind::Rtf), ("Untitled.odt", FormatKind::Odt)] {
            let key = Path::new(key);
            let wanted = PathBuf::from("Chosen").with_extension(key.extension().unwrap());
            assert_eq!(first_save_path("Chosen".into(), key, format), Some(wanted));
            assert!(first_save_path("Wrong.txt".into(), key, format).is_none());
        }
    }
}

/// Legacy separators to text whitespace, control markers dropped (Electron's
/// `importSession` for DOC).
pub(super) fn doc_text(raw: &str) -> String {
    raw.replace('\u{7}', "\t")
        .replace('\u{b}', "\n")
        .replace('\u{c}', "\n\n")
        .chars()
        .filter(|c| !matches!(*c as u32, 0x00..=0x08 | 0x0e..=0x1f))
        .collect()
}

/// A Word file's own embedded fonts (`word/fonts/*.odttf`), loaded for this
/// process only so the document's text is shown in them. Each family is
/// loaded under a private name (as Electron loads it under an alias only that
/// document's text uses), so it never stands in for an installed font or for
/// another document's. They are held in memory: never installed and never
/// written to disk. Saving keeps them in the file exactly as they arrived.
/// Returns the family names the document's runs use, lower case, with the
/// private name of each.
fn load_embedded_fonts((data, names): EmbeddedFonts, cx: &App) -> std::collections::HashMap<String, String> {
    if data.is_empty() {
        return Default::default();
    }
    let data: Vec<std::borrow::Cow<'static, [u8]>> = data.into_iter().map(std::borrow::Cow::Owned).collect();
    // A font the text system cannot read leaves the text to fall back.
    if cx.text_system().add_fonts(data).is_err() {
        return Default::default();
    }
    names.into_iter().map(|(family, alias)| (family.trim().to_lowercase(), alias)).collect()
}

/// A Word file's embedded font files under their private names, and the
/// family each name stands for.
type EmbeddedFonts = (Vec<Vec<u8>>, Vec<(String, String)>);

/// The embedded fonts a DOCX carries, taken out behind the reader guard.
/// Other formats carry none.
fn read_fonts(format: FormatKind, bytes: &[u8]) -> Result<EmbeddedFonts, OpenFailure> {
    if format != FormatKind::Docx {
        return Ok(Default::default());
    }
    read_guarded(format, || {
        let fonts = markie_office::docx::fonts::docx_embedded_fonts(bytes);
        Ok(markie_office::docx::fonts::aliased_embedded_fonts(&fonts))
    })
}

/// The embedded fonts, or none when the reader fails on them: a font table
/// it cannot read must not keep a readable document from opening. A panic
/// still goes to the crash log.
fn read_fonts_or_none(format: FormatKind, bytes: &[u8]) -> EmbeddedFonts {
    read_fonts(format, bytes).inspect_err(log_reader_crash).unwrap_or_default()
}

/// Why an Office file did not open. Its page says so in place of the
/// document (`render_open_failure`), and Markie stays up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OpenFailure {
    /// A plain sentence: what went wrong.
    pub reason: String,
    /// The reader's own words when it turned the file down, shown smaller
    /// under the reason.
    pub detail: Option<String>,
    /// The reader panicked: what the crash log keeps (message, place and
    /// backtrace). None when the reader turned the file down by itself.
    pub crash: Option<String>,
}

/// The crash log's kind for a reader that panicked on a file.
const READER_CRASH: &str = "office-reader";

/// "a Word document", for the sentences below.
fn kind_name(format: FormatKind) -> &'static str {
    match format {
        FormatKind::Docx => "a Word document",
        FormatKind::Doc => "a Word 97 document",
        FormatKind::Rtf => "an RTF document",
        FormatKind::Odt => "an OpenDocument text file",
        _ => "an Office document",
    }
}

impl OpenFailure {
    fn unreadable(error: &std::io::Error) -> Self {
        Self { reason: "Markie could not read the file from the disk.".into(), detail: Some(error.to_string()), crash: None }
    }

    fn unsupported() -> Self {
        Self { reason: "This format is not handled by the Office engine.".into(), detail: None, crash: None }
    }

    /// The reader turned the file down with an error of its own.
    fn refused(format: FormatKind, error: &OfficeError) -> Self {
        let reason = if error.code.ends_with("-limit") {
            "The file is larger or more complex than Markie can open.".to_string()
        } else if matches!(error.kind, ErrorKind::Zip | ErrorKind::Xml) {
            format!("The file looks damaged, or it is not really {}.", kind_name(format))
        } else {
            "Markie could not make sense of what is inside the file.".to_string()
        };
        Self { reason, detail: Some(error.message.clone()), crash: None }
    }

    /// The reader panicked. `report` is the guard's: the panic's message,
    /// then its place and backtrace when the app's panic hook is in.
    fn panicked(format: FormatKind, report: String) -> Self {
        Self {
            reason: "Markie ran into a problem while reading this file. It may be damaged.".into(),
            detail: None,
            crash: Some(format!("{} reader panicked: {report}", format.label())),
        }
    }

    /// One line for a notification, where there is no page to show it on:
    /// the reader's words as before, or the reason.
    pub fn notice(&self) -> String {
        match (&self.crash, &self.detail) {
            (Some(_), _) => format!("{} The details were saved to Markie’s crash log.", self.reason),
            (None, Some(detail)) => detail.clone(),
            (None, None) => self.reason.clone(),
        }
    }
}

/// Run an Office reader so that a panic inside it, on a damaged or hostile
/// file, comes back as an `OpenFailure` instead of ending Markie and every
/// window with it. The reader only reads bytes: nothing of GPUI's is held
/// while it runs, so nothing is left half-changed when it stops.
pub(super) fn read_guarded<T>(format: FormatKind, read: impl FnOnce() -> Result<T, OfficeError>) -> Result<T, OpenFailure> {
    match markie_core::render_boundary::project(read) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(OpenFailure::refused(format, &error)),
        Err(report) => Err(OpenFailure::panicked(format, report)),
    }
}

/// A DOCX, RTF or ODT file's document, read behind the guard.
pub(super) fn read_document(format: FormatKind, engine: Format, bytes: &[u8]) -> Result<OfficeDocument, OpenFailure> {
    read_guarded(format, || {
        reader_probe();
        open_rich_document(engine, bytes)
    })
}

/// A reader that panicked goes to the crash log (Help › Reveal Crash Log)
/// and becomes a report unless reports are off. A file the reader turned
/// down by itself is not a crash.
pub(super) fn log_reader_crash(failure: &OpenFailure) {
    if let Some(report) = &failure.crash {
        crate::logs::log_crash(READER_CRASH, report);
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: reads on this thread panic inside the reader while it is set.
    static TEST_PROBE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Debug and scene builds only: with a scratch `MARKIE_RS_DATA_DIR`,
/// `MARKIE_RS_OFFICE_READER_PROBE` makes the reader panic on every Word, RTF
/// or ODT file, to see the guard at work in the real app.
fn reader_probe() {
    #[cfg(test)]
    if TEST_PROBE.with(std::cell::Cell::get) {
        panic!("Office reader probe");
    }
    #[cfg(any(debug_assertions, feature = "scene"))]
    if std::env::var_os("MARKIE_RS_DATA_DIR").is_some() && std::env::var_os("MARKIE_RS_OFFICE_READER_PROBE").is_some() {
        panic!("Office reader probe");
    }
}

/// The page of an Office file Markie could not open: what happened, to
/// which file and why, in place of the document. The file is never written.
pub(super) fn render_open_failure(path: &Path, failure: &OpenFailure, cx: &mut Context<Workspace>) -> AnyElement {
    let theme = cx.theme().clone();
    let muted = theme.muted_foreground;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (retry, system) = (path.to_path_buf(), path.to_path_buf());
    v_flex()
        .id("office-open-failure")
        .size_full()
        .justify_center()
        .items_center()
        .p_8()
        .bg(theme.background)
        .child(
            v_flex()
                .w_full()
                .max_w(px(560.))
                .gap_3()
                .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child("Markie couldn’t open this file"))
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).truncate().child(name))
                .child(div().text_sm().child(failure.reason.clone()))
                .children(failure.detail.clone().map(|detail| div().text_xs().text_color(muted).child(detail)))
                .child(div().text_sm().text_color(muted).child("Nothing in the file was changed."))
                .child(
                    h_flex()
                        .gap_2()
                        .pt_1()
                        .child(Button::new("open-failure-retry").outline().small().label("Try again").on_click(cx.listener(
                            move |this, _, window, cx| {
                                // As Reload after a render failure: the place
                                // being left is this page, not a document.
                                this.doc = None;
                                this.open_path(&retry, window, cx);
                            },
                        )))
                        .child(Button::new("open-system").outline().small().label("Open in default app").on_click(move |_, _, cx| cx.open_with_system(&system))),
                )
                .when(failure.crash.is_some(), |page| {
                    page.child(div().text_xs().text_color(muted).child("The details were saved to Markie’s local crash log (Help → Reveal Crash Log)."))
                }),
        )
        .into_any_element()
}

fn view_for(editor: WordEditor, window: &mut Window, cx: &mut Context<Workspace>) -> (Entity<WordView>, Subscription) {
    let view = cx.new(|cx| WordView::new(editor, window, cx));
    let subscription = cx.subscribe_in(&view, window, |this: &mut Workspace, view, event: &WordViewEvent, window, cx| match event {
        WordViewEvent::RenderFailed(detail) => this.show_document_failure(detail, cx),
        WordViewEvent::Changed => {
            this.on_office_changed(cx);
            cx.notify();
        }
        WordViewEvent::ZoomReset => {
            this.zoom = 1.0;
            view.update(cx, |v, _| v.set_zoom(1.0));
            cx.notify();
        }
        WordViewEvent::History => this.on_show_history(&crate::actions::ShowHistory, window, cx),
        WordViewEvent::Zoom(zoom) => {
            // Electron's presets (0.75, 1.25) are finer than the shared
            // setting's tenths; the Word view keeps the exact preset.
            this.set_zoom(*zoom, cx);
            this.zoom = *zoom;
            cx.notify();
        }
    });
    (view, subscription)
}

/// Open an Office file. A failure, a reader panic included, comes back for
/// the caller to show in the document's place; a panic is already in the
/// crash log.
pub(super) fn open(path: &Path, format: FormatKind, window: &mut Window, cx: &mut Context<Workspace>) -> Result<OfficeDoc, OpenFailure> {
    let (bytes, baseline) = SourceVersion::read(path).map_err(|e| OpenFailure::unreadable(&e))?;
    if let Some(engine) = engine_format(format) {
        let document = read_document(format, engine, &bytes).inspect_err(log_reader_crash)?;
        let fonts = read_fonts_or_none(format, &bytes);
        let embedded = load_embedded_fonts(fonts, cx);
        let (view, subscription) = view_for(WordEditor::new(document), window, cx);
        view.update(cx, |v, _| v.embedded_fonts = embedded);
        return Ok(OfficeDoc { view, source: Source::Rich, baseline: Some(baseline), recovery_failed: false, output_cache: Default::default(), _subscription: subscription });
    }
    if format != FormatKind::Doc {
        return Err(OpenFailure::unsupported());
    }
    let placeholder = create_rich_document(Format::Docx, "Reading the Word 97 document…").map_err(|e| OpenFailure::refused(format, &e))?;
    let mut editor = WordEditor::new(placeholder);
    editor.host_read_only = true;
    let (view, subscription) = view_for(editor, window, cx);
    let reader = cx.background_spawn(async move { extract_legacy_doc_text_off_thread(&bytes, DocImportOptions::default()) });
    let target = view.clone();
    let opened = path.to_path_buf();
    cx.spawn(async move |this, cx| {
        let result = reader.await;
        this.update(cx, |this, cx| {
            let Some(OpenDoc { path, kind: DocKind::Office(office), .. }) = this.doc.as_mut() else { return };
            if *path != opened {
                return;
            }
            let (shown, text, warnings) = match result {
                Ok(extracted) => {
                    let text = doc_text(&extracted.text);
                    let mut warnings = vec!["Converted a text-only copy. The original DOC was not modified. Formatting and non-text content are not carried into this copy.".to_string()];
                    if text != extracted.text {
                        warnings.push("Legacy cell and line separators were converted to text whitespace. Unsupported field and control markers were omitted.".into());
                    }
                    warnings.extend(extracted.warnings);
                    // The page shows tabs as spaces; the TXT copy keeps them.
                    (text.replace('\t', "    "), Some(text), warnings)
                }
                Err(error) => (String::new(), None, vec![format!("This Word 97 document could not be read. {error}")]),
            };
            office.source = Source::LegacyDoc { text, warnings };
            if let Ok(document) = create_rich_document(Format::Docx, &shown) {
                target.update(cx, |view, cx| {
                    let mut editor = WordEditor::new(document);
                    editor.host_read_only = true;
                    view.editor = editor;
                    cx.notify();
                });
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
    Ok(OfficeDoc { view, source: Source::LegacyDoc { text: None, warnings: vec!["Reading text from this Word 97 document…".into()] }, baseline: Some(baseline), recovery_failed: false, output_cache: Default::default(), _subscription: subscription })
}

fn write_editor(editor: &mut WordEditor, baseline: &mut SourceVersion, path: &Path) -> anyhow::Result<Vec<u8>> {
    let bytes = editor.export().map_err(anyhow::Error::msg)?;
    *baseline = baseline.replace(path, &bytes)?;
    editor.mark_saved();
    Ok(bytes)
}

/// Write the document in its own format through the engine. Untouched
/// documents keep their bytes. `Ok(None)` when there was nothing to write.
fn write(office: &mut OfficeDoc, path: &Path, cx: &mut Context<Workspace>) -> anyhow::Result<Option<Vec<u8>>> {
    if !matches!(office.source, Source::Rich) {
        return Ok(None);
    }
    let (dirty, can_edit) = {
        let editor = &office.view.read(cx).editor;
        (editor.is_dirty(), editor.rich().can_edit)
    };
    if !dirty || !can_edit {
        return Ok(None);
    }
    let baseline = office.baseline.as_mut().ok_or_else(|| anyhow::anyhow!("Choose a file using Save As."))?;
    let bytes = office.view.update(cx, |view, cx| {
        let result = write_editor(&mut view.editor, baseline, path);
        cx.notify();
        result
    })?;
    office.recovery_failed = false;
    Ok(Some(bytes))
}

/// ⌘S. A failed write leaves the editor dirty and its baseline unchanged.
pub(super) fn save(office: &mut OfficeDoc, path: &Path, window: &mut Window, cx: &mut Context<Workspace>) -> Option<Vec<u8>> {
    match write(office, path, cx) {
        Ok(bytes) => bytes,
        Err(error) => {
            window.push_notification(format!("Markie could not save: {error:#}"), cx);
            None
        }
    }
}

fn format_id(format: FormatKind) -> &'static str {
    match format {
        FormatKind::Docx => "docx",
        FormatKind::Rtf => "rtf",
        FormatKind::Odt => "odt",
        FormatKind::Doc => "doc",
        _ => "other",
    }
}

impl Workspace {
    /// An edit in the Word view keeps a recovery revision 600 ms later, like
    /// Electron's document library. The file itself is written only by ⌘S or
    /// Save: an office file is never written on a timer.
    fn on_office_changed(&mut self, cx: &mut Context<Self>) {
        self._recovery_task = Task::ready(());
        let Some(OpenDoc { kind: DocKind::Office(office), .. }) = &self.doc else { return };
        if !office.is_dirty(cx) {
            return;
        }
        self._recovery_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(markie_core::office_recovery::RECOVERY_DEBOUNCE_MS))
                .await;
            // A DOCX export validates by reparsing the complete package. Run
            // that work off the UI thread; only the current edit may commit.
            let Ok(Some((id, generation, snapshot))) = this.update(cx, |this, cx| {
                let OpenDoc { kind: DocKind::Office(office), .. } = this.doc.as_ref()? else { return None };
                let editor = &office.view.read(cx).editor;
                editor.is_dirty().then(|| (office.view.entity_id(), (editor.structure_generation(), editor.generation()), editor.doc().clone()))
            }) else { return };
            let result = cx.background_executor().spawn(async move {
                markie_office::rich_document::export_rich_document(&snapshot).map_err(|error| error.message)
            }).await;
            let _ = this.update(cx, |this, cx| {
                let Some(OpenDoc { path, format, kind: DocKind::Office(office), .. }) = &this.doc else { return };
                let editor = &office.view.read(cx).editor;
                if office.view.entity_id() != id || !editor.is_dirty() || (editor.structure_generation(), editor.generation()) != generation {
                    return;
                }
                let saved = result.and_then(|bytes| this.keep_office_bytes(path, *format, &bytes, false));
                this.note_recovery_result(saved.is_err(), cx);
            });
        });
    }

    fn note_recovery_result(&mut self, failed: bool, cx: &mut Context<Self>) {
        if let Some(OpenDoc { kind: DocKind::Office(office), .. }) = &mut self.doc {
            office.recovery_failed = failed;
        }
        if self.side == super::SidePanel::History {
            self.refresh_versions();
        }
        cx.notify();
    }

    pub(super) fn keep_office_revision(&self, on_disk: bool, cx: &App) -> Result<(), String> {
        let Some(OpenDoc { path, format, kind: DocKind::Office(office), .. }) = &self.doc else { return Ok(()) };
        if !matches!(office.source, Source::Rich) || (!on_disk && !office.is_dirty(cx)) {
            return Ok(());
        }
        let bytes = office.view.read(cx).editor.export()?;
        self.keep_office_bytes(path, *format, &bytes, on_disk)
    }

    pub(super) fn keep_office_bytes(&self, path: &Path, format: FormatKind, bytes: &[u8], on_disk: bool) -> Result<(), String> {
        let rev = self.recovery.put(path, format_id(format), bytes).map_err(|e| e.to_string())?;
        if on_disk {
            self.recovery.mark_exported(path, rev.revision).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// A failed final checkpoint must not destroy the only copy of an edit.
    pub(super) fn office_flush_recovery(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self._recovery_task = Task::ready(());
        let result = self.keep_office_revision(false, cx);
        self.note_recovery_result(result.is_err(), cx);
        result
    }

    pub(super) fn office_can_leave(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Err(error) = self.office_flush_recovery(cx) {
            window.push_notification(format!("Document kept open. {error} Use Save As or try again."), cx);
            return false;
        }
        true
    }
    /// On open: a newer, unsaved revision from an earlier session is still in
    /// Recovery history. Say so instead of hiding it.
    pub(super) fn office_unsaved_notice(&self, path: &Path) -> Option<String> {
        let idx = self.recovery.index(path)?;
        let newest = idx.revisions.last()?;
        let on_disk = std::fs::read(path).map(|b| markie_core::clock::sha256_hex(&b)).ok();
        (idx.exported_revision != Some(newest.revision) && on_disk.as_deref() != Some(newest.sha256.as_str()))
            .then(|| "This document has unsaved changes from an earlier session. Open Recovery history to restore them.".to_string())
    }

    /// The office document's recovery revisions as history-panel rows.
    pub(super) fn office_versions(&self, path: &Path) -> Vec<markie_core::history::Version> {
        self.recovery
            .list(path)
            .into_iter()
            .map(|r| markie_core::history::Version {
                stamp: r.revision.to_string(),
                ms: Some(r.saved_at),
                bytes: r.size,
                meta: markie_core::history::VersionMeta { author: "user".into(), ..Default::default() },
            })
            .collect()
    }

    /// The words of an office revision, for the read-only preview.
    pub(super) fn office_version_text(&self, path: &Path, format: FormatKind, stamp: &str) -> Option<String> {
        let bytes = self.recovery.read(path, stamp.parse().ok()?)?;
        // The same guard as opening: the first revision is the opened file's
        // own bytes, and this simpler reader must not take Markie down on them.
        match markie_core::render_boundary::project(|| markie_core::doc_text::text_from_bytes(&bytes, format)) {
            Ok(text) => Some(text.unwrap_or_default()),
            Err(report) => {
                log_reader_crash(&OpenFailure::panicked(format, report));
                None
            }
        }
    }

    /// Restore a recovery revision, as Electron does: it becomes the newest
    /// revision and the open, unsaved document. The file is unchanged until
    /// the user saves.
    pub(super) fn restore_office_version(&mut self, stamp: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(OpenDoc { path, format, kind: DocKind::Office(_), .. }) = &self.doc else { return };
        let (path, format) = (path.clone(), *format);
        let Some(revision) = stamp.parse().ok() else { return };
        // Pin the selected bytes first: checkpointing the open editor may
        // evict the oldest revision. Validate before changing history.
        let Some(bytes) = self.recovery.read(&path, revision) else {
            return window.push_notification("This recovery revision is no longer available.", cx);
        };
        let Some(engine) = engine_format(format) else { return };
        let document = match read_document(format, engine, &bytes) {
            Ok(d) => d,
            Err(failure) => {
                log_reader_crash(&failure);
                return window.push_notification(format!("This revision could not be opened. {}", failure.notice()), cx);
            }
        };
        if !self.office_can_leave(window, cx) { return; }
        let restored = match self.recovery.restore(&path, revision) {
            Err(markie_core::office_recovery::RecoveryError::NotFound) => self.recovery.put(&path, format_id(format), &bytes),
            result => result.map(|(_, rev)| rev),
        };
        if let Err(error) = restored {
            return window.push_notification(error.to_string(), cx);
        }
        if let Some(OpenDoc { kind: DocKind::Office(office), .. }) = &self.doc {
            office.view.update(cx, |view, cx| {
                view.editor = WordEditor::new_unsaved(document);
                cx.notify();
            });
        }
        window.push_notification("Restored a recovery revision. The file was not changed. Save to keep it.", cx);
        self.refresh_versions();
        cx.notify();
    }
}

/// `report (converted).txt` next to the original, never over another file.
fn copy_path(original: &Path) -> PathBuf {
    let dir = original.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = original.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Document".into());
    let first = dir.join(format!("{stem} (converted).txt"));
    if !first.exists() {
        return first;
    }
    (2..).map(|n| dir.join(format!("{stem} (converted {n}).txt"))).find(|p| !p.exists()).expect("an unused name exists")
}

/// `<stem> converted.txt` next to the source, never over another file.
fn unused(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let stem = name.strip_suffix(".txt").unwrap_or(name);
    (2..).map(|n| dir.join(format!("{stem} {n}.txt"))).find(|p| !p.exists()).expect("an unused name exists")
}

/// Electron's "Import a text copy?" for HTML, as a banner over the preview.
pub(super) fn html_banner(name: &str, cx: &mut Context<Workspace>) -> AnyElement {
    let theme = cx.theme().clone();
    h_flex()
        .px_4()
        .py_2()
        .gap_3()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.info.opacity(0.12))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .text_xs()
                .child(format!("{name} is a HTML document. Markie can create a new, editable TXT copy of its supported text."))
                .child("This is not native HTML editing. Formatting, pictures, comments and other document features may be omitted. Nothing in the original file will be changed."),
        )
        .child(
            Button::new("html-txt-copy")
                .small()
                .primary()
                .flex_none()
                .label("Create text copy")
                .on_click(cx.listener(|this, _, window, cx| this.save_html_copy(window, cx))),
        )
        .into_any_element()
}

impl Workspace {
    /// Convert the open HTML file with the office engine's importer and open
    /// the TXT copy. The original is never written.
    fn save_html_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use markie_office::document_import::{AdditionalDocumentFormat, AdditionalDocumentInput, DocumentImportLimits, convert_additional_document};
        let Some(OpenDoc { path, kind: DocKind::Html, .. }) = &self.doc else { return };
        let path = path.clone();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let result = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|bytes| {
            convert_additional_document(
                &AdditionalDocumentInput { name: &name, bytes: &bytes, format: AdditionalDocumentFormat::Html },
                DocumentImportLimits::default(),
            )
            .map_err(|e| e.message.clone())
        });
        match result {
            Ok(copy) => {
                let target = unused(path.parent().unwrap_or(Path::new(".")), &copy.name);
                match markie_core::save::atomic_write(&target, &copy.bytes) {
                    Ok(()) => self.open_path(&target, window, cx),
                    Err(e) => window.push_notification(format!("Markie could not write the TXT copy: {e}"), cx),
                }
            }
            Err(message) => window.push_notification(message, cx),
        }
    }

    fn save_doc_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(OpenDoc { path, kind: DocKind::Office(office), .. }) = &self.doc else { return };
        let Source::LegacyDoc { text: Some(text), .. } = &office.source else { return };
        let target = copy_path(path);
        match markie_core::save::atomic_write(&target, text.as_bytes()) {
            Ok(()) => self.open_path(&target, window, cx),
            Err(error) => window.push_notification(format!("Markie could not write the TXT copy: {error}"), cx),
        }
    }
}

/// Electron's `.docs-status` wording (`document-workspace.tsx`): whether
/// the file holds the latest words, and the hover detail.
pub(super) fn file_status(untitled: bool, dirty: bool) -> (&'static str, &'static str) {
    if untitled {
        ("Not saved to a file yet", "Kept safe on this Mac as you type. Save file to choose where it goes.")
    } else if dirty {
        ("Edited", "Your changes are kept safe on this Mac. Save file to write them to the file.")
    } else {
        ("Saved", "Saved")
    }
}

/// The right side of the strip: `49 words · DOCX`, and a note past the
/// first million characters (UTF-16 units, as JavaScript counts them).
#[cfg(test)]
pub(super) fn word_summary(text: &str, format: FormatKind) -> String {
    word_summary_counts(text.split_whitespace().count(), text.encode_utf16().count(), format)
}

fn word_summary_counts(words: usize, utf16_len: usize, format: FormatKind) -> String {
    let format = match format {
        FormatKind::Docx => "DOCX",
        FormatKind::Rtf => "RTF",
        FormatKind::Odt => "ODT",
        _ => "DOC",
    };
    let long = utf16_len > 1024 * 1024;
    format!("{words} words · {format}{}", if long { " · First 1M characters searchable" } else { "" })
}

/// `color-mix(in srgb, a, b share)`.
fn mix(a: Hsla, b: Hsla, share: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    let at = |x: f32, y: f32| x * (1. - share) + y * share;
    Rgba { r: at(a.r, b.r), g: at(a.g, b.g), b: at(a.b, b.b), a: at(a.a, b.a) }.into()
}

/// Electron's `.docs-status` footer under the page: 38 px with a top rule
/// of the border mixed 10% toward the text colour, 18 px side padding and
/// gap, 12 px muted text. It follows every edit and save.
fn status_strip(office: &OfficeDoc, untitled: bool, format: FormatKind, cx: &mut Context<Workspace>) -> AnyElement {
    let theme = cx.theme().clone();
    let view = office.view.read(cx);
    let (label, detail) = if office.recovery_failed && view.editor.is_dirty() {
        ("Recovery unavailable · Save As to keep your changes", "Your edits are still here. Save a copy before closing this document.")
    } else {
        file_status(untitled, view.editor.is_dirty())
    };
    let line = super::doc_toolbar::status_line(label, detail);
    let detail = super::ui::device_words(detail);
    let summary = word_summary_counts(view.editor.word_count(), view.editor.text_utf16_len(), format);
    h_flex()
        .id("office-status")
        .flex_none()
        .h(px(38.))
        .border_t_1()
        .border_color(mix(theme.border, theme.foreground, 0.1))
        .bg(theme.background)
        .px(px(18.))
        .gap(px(18.))
        .text_size(px(12.))
        .text_color(theme.muted_foreground)
        .child(
            div()
                .id("office-status-file")
                .flex_1()
                .min_w_0()
                .truncate()
                .child(line)
                .pointer_tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(window, cx)),
        )
        .child(div().flex_none().child(summary))
        .into_any_element()
}

pub(super) fn render(office: &OfficeDoc, untitled: bool, format: FormatKind, zoom: f32, cx: &mut Context<Workspace>) -> AnyElement {
    let history = matches!(office.source, Source::Rich);
    office.view.update(cx, |view, _| {
        view.set_zoom(zoom);
        view.history = history;
    });
    let theme = cx.theme().clone();
    let banner = match &office.source {
        Source::Rich => None,
        Source::LegacyDoc { text, warnings } => Some(
            h_flex()
                .px_4()
                .py_2()
                .gap_3()
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.info.opacity(0.12))
                .child(v_flex().flex_1().min_w_0().gap_0p5().text_xs().children(warnings.iter().map(|w| div().child(w.clone()))))
                .when(text.is_some(), |d| {
                    d.child(Button::new("doc-txt-copy").small().primary().flex_none().label("Save a TXT copy").on_click(cx.listener(|this, _, window, cx| this.save_doc_copy(window, cx))))
                }),
        ),
    };
    let status = matches!(office.source, Source::Rich).then(|| status_strip(office, untitled, format, cx));
    v_flex().size_full().children(banner).child(div().flex_1().min_h_0().child(office.view.clone())).children(status).into_any_element()
}

/// Damaged Office files fail safely (ENG-9541). Every file here is made up
/// in the test from synthetic words, never taken from a real document.
#[cfg(test)]
mod open_failure_tests {
    use super::*;
    use ::core::prelude::v1::test;
    use markie_office::rich_document::export_rich_document;
    use markie_office::zip::{DEFAULT_ZIP_LIMITS, ZipEntry, read_zip, write_zip};

    const WORDS: &str = "Synthetic heading\nA made-up paragraph about nothing in particular.\nA third line, 42.";

    fn good(format: Format) -> Vec<u8> {
        export_rich_document(&create_rich_document(format, WORDS).unwrap()).unwrap()
    }

    fn package(parts: &[(&str, &str)]) -> Vec<u8> {
        let entries: Vec<ZipEntry> = parts.iter().map(|(name, data)| ZipEntry::new(*name, data.as_bytes())).collect();
        write_zip(&entries, DEFAULT_ZIP_LIMITS).unwrap()
    }

    /// The same package with one part's bytes swapped, its checksums right.
    fn with_part(package: &[u8], name: &str, data: &[u8]) -> Vec<u8> {
        let mut entries = read_zip(package, DEFAULT_ZIP_LIMITS).unwrap();
        entries.iter_mut().find(|e| e.name == name).unwrap_or_else(|| panic!("no {name}")).data = data.to_vec();
        write_zip(&entries, DEFAULT_ZIP_LIMITS).unwrap()
    }

    fn read(format: FormatKind, bytes: &[u8]) -> Result<OfficeDocument, OpenFailure> {
        read_document(format, engine_format(format).unwrap(), bytes)
    }

    fn probed<T>(work: impl FnOnce() -> T) -> T {
        TEST_PROBE.with(|p| p.set(true));
        let out = work();
        TEST_PROBE.with(|p| p.set(false));
        out
    }

    #[test]
    fn damaged_word_rtf_and_odt_files_say_why_instead_of_opening() {
        let docx = good(Format::Docx);
        let odt = good(Format::Odt);
        let cases: Vec<(&str, FormatKind, Vec<u8>)> = vec![
            ("an empty .docx", FormatKind::Docx, Vec::new()),
            ("words in a .docx", FormatKind::Docx, b"Synthetic words, not a Word package.".to_vec()),
            ("a .docx cut in half", FormatKind::Docx, docx[..docx.len() / 2].to_vec()),
            ("a .docx with broken XML", FormatKind::Docx, with_part(&docx, "word/document.xml", b"<w:document><w:body><w:p>")),
            ("a PowerPoint package named .docx", FormatKind::Docx, package(&[("[Content_Types].xml", "<Types/>"), ("ppt/presentation.xml", "<p:presentation/>")])),
            ("an Excel package named .docx", FormatKind::Docx, package(&[("[Content_Types].xml", "<Types/>"), ("xl/workbook.xml", "<workbook/>")])),
            ("an unclosed .rtf", FormatKind::Rtf, b"{\\rtf1\\ansi Synthetic words never closed".to_vec()),
            ("words in a .rtf", FormatKind::Rtf, b"Synthetic words, not RTF.".to_vec()),
            ("an .odt cut in half", FormatKind::Odt, odt[..odt.len() / 2].to_vec()),
            ("words in an .odt", FormatKind::Odt, b"Synthetic words, not an OpenDocument package.".to_vec()),
        ];
        for (what, format, bytes) in cases {
            let failure = read(format, &bytes).expect_err(what);
            assert!(failure.crash.is_none(), "{what}: the reader turned it down, it did not crash: {failure:?}");
            assert!(!failure.reason.is_empty(), "{what}");
            let detail = failure.detail.clone().unwrap_or_else(|| panic!("{what}: the reader's own words are kept"));
            // A notification, where there is no page, says what it said before.
            assert_eq!(failure.notice(), detail, "{what}");
        }
        let broken = read(FormatKind::Docx, b"Synthetic words").unwrap_err();
        assert_eq!(broken.reason, "The file looks damaged, or it is not really a Word document.");
    }

    #[test]
    fn a_panic_inside_the_reader_becomes_the_failure_page_and_markie_carries_on() {
        let docx = good(Format::Docx);
        let failure = probed(|| read(FormatKind::Docx, &docx)).expect_err("the reader panicked");
        assert_eq!(failure.reason, "Markie ran into a problem while reading this file. It may be damaged.");
        assert_eq!(failure.detail, None);
        let report = failure.crash.clone().expect("the panic is kept for the crash log");
        assert!(report.starts_with("Word reader panicked: Office reader probe"), "{report}");
        assert!(failure.notice().ends_with("The details were saved to Markie’s crash log."), "{}", failure.notice());
        // RTF and ODT are behind the same guard.
        for format in [FormatKind::Rtf, FormatKind::Odt] {
            let bytes = good(engine_format(format).unwrap());
            let failure = probed(|| read(format, &bytes)).expect_err("the reader panicked");
            assert!(failure.crash.unwrap().starts_with(&format!("{} reader panicked", format.label())));
        }
        // The next file opens as if nothing happened.
        let reopened = read(FormatKind::Docx, &docx).expect("a good file still opens");
        assert!(reopened.text.contains("made-up paragraph"));
    }

    #[test]
    fn a_reader_panic_is_written_to_the_crash_log() {
        let docx = good(Format::Docx);
        let failure = probed(|| read(FormatKind::Docx, &docx)).unwrap_err();
        // `log_reader_crash` writes to Markie's own crash log; a scratch one
        // here, so the test never touches the real data folder.
        let dir = tempfile::tempdir().unwrap();
        let log = crate::logs::CrashLog::new(dir.path());
        assert!(log.log(READER_CRASH, failure.crash.as_deref().unwrap()));
        let written = log.read();
        assert!(written.contains("] office-reader Word reader panicked: Office reader probe"), "{written}");
        // A file the reader turned down is not a crash: nothing to log.
        assert!(read(FormatKind::Docx, b"Synthetic words").unwrap_err().crash.is_none());
    }

    #[test]
    fn a_panic_of_any_kind_is_caught_not_only_the_probe() {
        let failure = read_guarded(FormatKind::Odt, || -> Result<(), OfficeError> {
            let parts: Vec<u8> = Vec::new();
            // What a reader bug looks like: an index past the end.
            let _ = parts[parts.len() + 1];
            Ok(())
        })
        .unwrap_err();
        assert!(failure.crash.unwrap().starts_with("OpenDocument reader panicked: index out of bounds"));
    }

    #[test]
    fn excel_and_powerpoint_files_never_reach_a_reader() {
        let dir = tempfile::tempdir().unwrap();
        let zip = package(&[("[Content_Types].xml", "<Types/>"), ("xl/workbook.xml", "<workbook><never-closed>")]);
        for name in ["Synthetic budget.xlsx", "Synthetic deck.pptx", "Synthetic sheet.xls", "Synthetic slides.ppt", "Synthetic sheet.ods", "Synthetic slides.odp"] {
            let path = dir.path().join(name);
            std::fs::write(&path, &zip[..zip.len() / 2]).unwrap();
            let format = markie_core::formats::classify(name);
            assert_eq!(format, FormatKind::Unsupported, "{name}");
            assert!(engine_format(format).is_none(), "{name}");
            assert!(matches!(markie_core::document::open(&path), Err(markie_core::document::OpenError::Unsupported)), "{name}");
        }
    }

    #[test]
    fn good_files_open_exactly_as_before() {
        for format in [Format::Docx, Format::Rtf, Format::Odt] {
            let bytes = good(format);
            let kind = match format {
                Format::Docx => FormatKind::Docx,
                Format::Rtf => FormatKind::Rtf,
                Format::Odt => FormatKind::Odt,
            };
            let guarded = read(kind, &bytes).expect("a good file opens");
            let direct = open_rich_document(format, &bytes).unwrap();
            assert_eq!(guarded.text, direct.text);
            assert_eq!(export_rich_document(&guarded).unwrap(), export_rich_document(&direct).unwrap());
            assert_eq!(read_fonts(kind, &bytes).unwrap(), EmbeddedFonts::default());
        }
    }

    /// Thousands of damaged copies of good files, made from a fixed seed:
    /// whatever a reader does with them, the guard hands back a document or
    /// a failure. Nothing unwinds past it.
    #[test]
    fn damaged_copies_never_take_markie_down() {
        let mut seed = 0x9541_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let docx = good(Format::Docx);
        let odt = good(Format::Odt);
        let rtf = good(Format::Rtf);
        let part = |package: &[u8], name: &str| read_zip(package, DEFAULT_ZIP_LIMITS).unwrap().into_iter().find(|e| e.name == name).unwrap().data;
        let targets = [
            (FormatKind::Docx, Some("word/document.xml"), docx.clone(), part(&docx, "word/document.xml")),
            (FormatKind::Docx, None, docx.clone(), docx.clone()),
            (FormatKind::Odt, Some("content.xml"), odt.clone(), part(&odt, "content.xml")),
            (FormatKind::Rtf, None, rtf.clone(), rtf.clone()),
        ];
        let (mut opened, mut refused, mut crashed) = (0, 0, 0);
        for (format, inner, package, original) in &targets {
            for _ in 0..1000 {
                let mut bytes = original.clone();
                match next() % 4 {
                    0 => {
                        for _ in 0..1 + next() % 8 {
                            let at = (next() as usize) % bytes.len();
                            bytes[at] = next() as u8;
                        }
                    }
                    1 => bytes.truncate((next() as usize) % bytes.len()),
                    2 => {
                        let at = (next() as usize) % bytes.len();
                        let len = ((next() as usize) % 64).min(bytes.len() - at);
                        bytes.drain(at..at + len);
                    }
                    _ => {
                        let at = (next() as usize) % bytes.len();
                        const NOISE: &[u8] = b"<>/=\"{}\\ :w0x";
                        let insert: Vec<u8> = (0..1 + next() % 16).map(|_| NOISE[(next() as usize) % NOISE.len()]).collect();
                        bytes.splice(at..at, insert);
                    }
                }
                let file = match inner {
                    Some(name) => with_part(package, name, &bytes),
                    None => bytes,
                };
                match read(*format, &file) {
                    Ok(_) => opened += 1,
                    Err(OpenFailure { crash: None, .. }) => refused += 1,
                    Err(OpenFailure { crash: Some(_), .. }) => crashed += 1,
                }
            }
        }
        eprintln!("damaged copies: {opened} opened, {refused} turned down, {crashed} reader panics caught");
        assert_eq!(opened + refused + crashed, 4000);
    }
}

#[cfg(test)]
mod status_tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn the_strip_says_whether_the_file_has_the_latest_words() {
        assert_eq!(file_status(false, false).0, "Saved");
        assert_eq!(file_status(false, true).0, "Edited");
        assert_eq!(file_status(true, false).0, "Not saved to a file yet");
        assert_eq!(file_status(true, true).0, "Not saved to a file yet");
        assert!(file_status(false, true).1.starts_with("Your changes are kept safe"));
    }

    #[test]
    fn words_count_like_electrons_whitespace_split() {
        assert_eq!(word_summary("  Two\nwords  ", FormatKind::Docx), "2 words · DOCX");
        assert_eq!(word_summary("", FormatKind::Rtf), "0 words · RTF");
        assert_eq!(word_summary("a\tb c", FormatKind::Odt), "3 words · ODT");
        let long = "x".repeat(1024 * 1024 + 1);
        assert_eq!(word_summary(&long, FormatKind::Docx), "1 words · DOCX · First 1M characters searchable");
    }

    #[test]
    fn unreadable_fonts_leave_the_document_to_open_without_them() {
        for bytes in [&b"not a zip"[..], &b"PK\x03\x04 truncated"[..], &[][..]] {
            assert_eq!(read_fonts_or_none(FormatKind::Docx, bytes), EmbeddedFonts::default());
        }
    }
}

use gpui_kit::prelude::FluentBuilder as _;
