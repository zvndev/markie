//! Darkmown `.wd` documents (PARITY.md section 18): the port of
//! `darkmown-document-editor.tsx`.
//!
//! The source is the document; runtime state exists only in the disposable
//! frame. Split is the default view. The preview compiles on every edit in a
//! disposable compiler web view, and shows controls inactive until the person
//! trusts this exact text; any edit revokes trust. Reset state rebuilds the
//! frame from authored defaults. Errors keep the source editable and offer a
//! retry. The frame itself is a wry island (`markie_web::island`).
//!
//! Trust and Reset state belong to the text, not the window: on iPad, where
//! there can be several windows, Trust in one holds in every window showing
//! the same text, and Revoke trust and Reset state reach them all
//! (`SharedTrust`). The Mac has one window, so nothing changes there.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::Editor;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use markie_web::darkmown::preview::{ColorScheme, Compiled, PreviewOptions, build_preview, frame_sandbox};
use markie_web::island::{Bounds as IslandBounds, Compiler, DarkmownFrame, PictureScopes};

use super::Workspace;
use crate::themes;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Source,
    Preview,
    Split,
}

const TIME_BUDGET: &str = "Interactive preview exceeded its time budget. The local compiler was stopped; your source remains available to edit and save.";

/// Desktop super-nightly in Electron: pictures beside the file and links to
/// the browser. Off unless `MARKIE_RS_NIGHTLY=1`, as in a stable build.
fn nightly() -> bool {
    std::env::var("MARKIE_RS_NIGHTLY").is_ok_and(|v| v == "1")
}

/// Trust and Reset state for each text a window shows, shared by every
/// window and kept in memory only, as trust always was. Each window holds
/// the entry for the text it shows; an entry no window holds any more is
/// dropped. So an edit, or leaving the document, ends trust once no other
/// window shows that exact text, as an edit or leaving ended it before.
#[derive(Clone, Default)]
struct SharedTrust(Rc<RefCell<SharedTexts>>);

impl Global for SharedTrust {}

#[derive(Default)]
struct SharedText {
    trusted: bool,
    /// Bumped by Reset state (and Retry preview) in any window.
    reset: u64,
    /// The workspaces (one a window) showing this text.
    holders: Vec<AnyWeakEntity>,
}

type SharedTexts = HashMap<u64, SharedText>;

/// `holder` lets go of the text it held and holds `h` instead (None:
/// nothing), and every entry no live holder holds any more is dropped.
/// Returns the entry for `h`: (trusted, reset count).
fn hold(texts: &mut SharedTexts, held: &mut Option<u64>, h: Option<u64>, holder: AnyWeakEntity) -> (bool, u64) {
    // A closed window's workspace is gone: it holds nothing, and a text
    // only it held must not pass its trust to the next window to show it.
    texts.retain(|_, text| {
        text.holders.retain(|w| w.upgrade().is_some());
        !text.holders.is_empty()
    });
    if *held != h {
        if let Some(old) = *held
            && let Some(text) = texts.get_mut(&old)
        {
            text.holders.retain(|w| w.entity_id() != holder.entity_id());
            if text.holders.is_empty() {
                texts.remove(&old);
            }
        }
        if let Some(h) = h {
            texts.entry(h).or_default().holders.push(holder);
        }
        *held = h;
    }
    h.and_then(|h| texts.get(&h)).map_or((false, 0), |t| (t.trusted, t.reset))
}

fn shared_trust(cx: &mut App) -> Rc<RefCell<SharedTexts>> {
    if let Some(shared) = cx.try_global::<SharedTrust>() {
        return shared.0.clone();
    }
    let shared = SharedTrust::default();
    cx.set_global(shared.clone());
    shared.0
}

/// Whether the text `h` is trusted: it is when some window trusted it and a
/// window still shows it.
fn text_trusted(h: u64, cx: &App) -> bool {
    cx.try_global::<SharedTrust>().is_some_and(|s| s.0.borrow().get(&h).is_some_and(|t| t.trusted))
}

pub(super) struct DarkmownState {
    pub mode: Mode,
    /// The text whose shared entry this window holds (`SharedTrust`).
    held: Option<u64>,
    /// The entry's Reset state count this window has acted on.
    reset_seen: u64,
    frame: Option<Rc<DarkmownFrame>>,
    compiler: Option<(Compiler, Instant, u64)>,
    compiled: Option<(u64, Result<Compiled, String>)>,
    /// What the frame shows: (text, trusted, reset, scheme, picture base).
    shown: Option<(u64, bool, u64, bool, Option<String>)>,
    warnings: Vec<String>,
    error: Option<String>,
    scopes: PictureScopes,
    projected_dark: Option<bool>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    polling: bool,
    active: bool,
}

impl Default for DarkmownState {
    fn default() -> Self {
        Self {
            mode: Mode::Split,
            held: None,
            reset_seen: 0,
            frame: None,
            compiler: None,
            compiled: None,
            shown: None,
            warnings: vec![],
            error: None,
            scopes: PictureScopes::default(),
            projected_dark: None,
            bounds: Rc::new(Cell::new(None)),
            polling: false,
            active: false,
        }
    }
}

/// `MARKIE_RS_DEBUG_WD=1` traces compiles and frame updates to stderr.
fn trace(message: impl FnOnce() -> String) {
    if std::env::var("MARKIE_RS_DEBUG_WD").is_ok_and(|v| v == "1") {
        let message = message();
        // iPad: an app the UI tests launch has no stderr anyone reads, so the
        // lines also go to the container's tmp/markie-wd-trace.log (AuditJTests K20).
        #[cfg(target_os = "ios")]
        {
            use std::io::Write as _;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("markie-wd-trace.log")) {
                let _ = writeln!(f, "markie-rs wd: {message}");
            }
        }
        eprintln!("markie-rs wd: {message}");
    }
}

fn hash(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

fn island_bounds(b: Bounds<Pixels>) -> IslandBounds {
    IslandBounds { x: f32::from(b.origin.x) as f64, y: f32::from(b.origin.y) as f64, width: f32::from(b.size.width) as f64, height: f32::from(b.size.height) as f64 }
}

impl Workspace {
    pub(super) fn is_darkmown_doc(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.format == markie_core::formats::FormatKind::Darkmown && !d.large && matches!(d.kind, super::DocKind::Text { .. }))
    }

    /// Before each render: compile what changed, put the right document in
    /// the frame, and keep the frame hidden whenever it must not be seen
    /// (another document, Source mode, or any GPUI layer over it:
    /// `Workspace::web_views_covered`).
    pub(super) fn sync_darkmown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.is_darkmown_doc() && self.darkmown.mode != Mode::Source;
        // The Live Docs preview panel also sits over the document.
        let overlay = self.web_views_covered(window, cx) || self.live_docs.preview.is_some();
        if !wanted {
            if let Some(frame) = &self.darkmown.frame {
                let _ = frame.set_visible(false);
            }
            if !self.is_darkmown_doc() && self.darkmown.active {
                // Leaving the document drops its runtime state, and its
                // trust unless another window shows the same text.
                self.darkmown_hold(None, cx);
                self.darkmown = DarkmownState::default();
            }
            return;
        }
        self.darkmown.active = true;
        let text = self.current_text(cx);
        let h = hash(&text);
        // An edit lets go of the old text's trust and starts untrusted.
        let (trusted, reset) = self.darkmown_hold(Some(h), cx);
        if reset != self.darkmown.reset_seen {
            self.darkmown.reset_seen = reset;
            // A retry, here or in another window, recompiles too.
            if self.darkmown.compiled.as_ref().is_some_and(|(_, r)| r.is_err()) {
                self.darkmown.compiled = None;
            }
        }
        let dark = themes::palette(cx).dark;

        // Compile the current text, once per text.
        let have = self.darkmown.compiled.as_ref().is_some_and(|(k, _)| *k == h);
        let running = self.darkmown.compiler.as_ref().is_some_and(|(_, _, k)| *k == h);
        if !have && !running {
            match Compiler::start(window, &text) {
                Ok(c) => {
                    trace(|| format!("compile started for {h:x}"));
                    self.darkmown.compiler = Some((c, Instant::now(), h))
                }
                Err(e) => self.darkmown.compiled = Some((h, Err(e))),
            }
        }
        self.poll_compiler(window, cx);

        // The frame, made once per window.
        if self.darkmown.frame.is_none() {
            let start = self.darkmown.bounds.get().map(island_bounds).unwrap_or(IslandBounds { x: 0.0, y: 0.0, width: 1.0, height: 1.0 });
            match DarkmownFrame::new(window, start, self.darkmown.scopes.clone(), |_| {}) {
                Ok(f) => {
                    trace(|| "preview frame created".into());
                    self.darkmown.frame = Some(Rc::new(f))
                }
                Err(e) => self.darkmown.error = Some(format!("The preview could not start: {e}")),
            }
        }
        let Some(frame) = self.darkmown.frame.clone() else { return };
        let visible = !overlay && self.darkmown.bounds.get().is_some();
        trace(|| format!("frame visible={visible} overlay={overlay} bounds={:?}", self.darkmown.bounds.get()));
        let _ = frame.set_visible(visible);

        let links = nightly();
        let picture_base = if nightly() { self.doc.as_ref().and_then(|d| d.path.parent()).and_then(|dir| self.darkmown.scopes.scope_for(dir)) } else { None };
        match self.darkmown.compiled.as_ref().filter(|(k, _)| *k == h).map(|(_, r)| r.clone()) {
            Some(Ok(compiled)) => {
                let key = (h, trusted, reset, if trusted { false } else { dark }, picture_base.clone());
                if self.darkmown.shown.as_ref() != Some(&key) {
                    let options = PreviewOptions { color_scheme: Some(if dark { ColorScheme::Dark } else { ColorScheme::Light }), links, picture_base };
                    match build_preview(&compiled, trusted, &options) {
                        Ok(preview) => {
                            self.darkmown.warnings = preview.warnings;
                            self.darkmown.error = None;
                            let shown = frame.set_preview(&preview.src_doc, frame_sandbox(trusted, links), dark);
                            trace(|| format!("frame shows {h:x} trusted={trusted} sandbox={:?} warnings={} {:?}", frame_sandbox(trusted, links), self.darkmown.warnings.len(), shown.is_ok()));
                            self.darkmown.projected_dark = Some(dark);
                        }
                        Err(e) => {
                            self.darkmown.error = Some(e);
                            let _ = frame.clear();
                        }
                    }
                    self.darkmown.shown = Some(key);
                }
                // A running trusted frame follows the app's tone by message.
                if trusted && self.darkmown.projected_dark != Some(dark) {
                    let _ = frame.project_theme(dark);
                    self.darkmown.projected_dark = Some(dark);
                }
            }
            Some(Err(e)) => {
                self.darkmown.error = Some(e);
                self.darkmown.warnings.clear();
                if self.darkmown.shown.as_ref().is_some_and(|s| s.0 != h) || self.darkmown.shown.is_some() {
                    let _ = frame.clear();
                    self.darkmown.shown = None;
                }
            }
            None => {}
        }
    }

    /// Takes a finished compile, or times it out. True when nothing is pending.
    fn take_compile(&mut self) -> bool {
        if let Some((compiler, started, h)) = &self.darkmown.compiler {
            if let Some(result) = compiler.take() {
                trace(|| format!("compiled {h:x} in {:?}: {}", started.elapsed(), match &result { Ok(c) => format!("ok, title {:?}, {} bytes", c.title, c.body_html.len()), Err(e) => format!("error {e}") }));
                self.darkmown.compiled = Some((*h, result));
                self.darkmown.compiler = None;
            } else if started.elapsed() > Duration::from_secs(10) {
                trace(|| format!("compile {h:x} timed out"));
                self.darkmown.compiled = Some((*h, Err(TIME_BUDGET.into())));
                self.darkmown.compiler = None;
            }
        }
        self.darkmown.compiler.is_none()
    }

    /// Polls the compiler on its own schedule, not on renders: a window that
    /// is not drawing still finishes its compile.
    fn poll_compiler(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.take_compile() || self.darkmown.polling {
            return;
        }
        self.darkmown.polling = true;
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(30)).await;
                let done = this
                    .update(cx, |this, cx| {
                        let done = this.take_compile();
                        if done {
                            this.darkmown.polling = false;
                            cx.notify();
                        }
                        done
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// The document menu's `view-darkmown-*` commands, enabled for a .wd only.
    pub(super) fn darkmown_command(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if !self.is_darkmown_doc() {
            return;
        }
        self.darkmown.mode = mode;
        cx.notify();
    }

    pub(super) fn on_darkmown_source_view(&mut self, _: &crate::actions::DarkmownSourceView, _: &mut Window, cx: &mut Context<Self>) {
        self.darkmown_command(Mode::Source, cx);
    }

    pub(super) fn on_darkmown_preview_view(&mut self, _: &crate::actions::DarkmownPreviewView, _: &mut Window, cx: &mut Context<Self>) {
        self.darkmown_command(Mode::Preview, cx);
    }

    pub(super) fn on_darkmown_split_view(&mut self, _: &crate::actions::DarkmownSplitView, _: &mut Window, cx: &mut Context<Self>) {
        self.darkmown_command(Mode::Split, cx);
    }

    /// page.tsx lists an enabled document command as "View: <label>".
    pub(super) fn darkmown_palette(&self) -> Vec<(&'static str, Mode)> {
        if !self.is_darkmown_doc() {
            return Vec::new();
        }
        vec![
            ("View: Darkmown Source", Mode::Source),
            ("View: Darkmown Preview", Mode::Preview),
            ("View: Darkmown Source and Preview", Mode::Split),
        ]
    }

    /// Hold the shared entry for the text `h` (None: hold nothing), letting
    /// go of the one held before, and read it: (trusted, reset count).
    /// Entries no live window holds are dropped on the way.
    fn darkmown_hold(&mut self, h: Option<u64>, cx: &mut Context<Self>) -> (bool, u64) {
        let shared = shared_trust(cx);
        let me = cx.weak_entity().into();
        hold(&mut shared.borrow_mut(), &mut self.darkmown.held, h, me)
    }

    /// Change the shared entry of the text this window shows, then redraw
    /// every window, so each one shows the change.
    fn darkmown_change(&mut self, change: impl FnOnce(&mut SharedText), cx: &mut Context<Self>) {
        let h = hash(&self.current_text(cx));
        self.darkmown_hold(Some(h), cx);
        if let Some(text) = shared_trust(cx).borrow_mut().get_mut(&h) {
            change(text);
        }
        cx.refresh_windows();
    }

    fn darkmown_trust(&mut self, cx: &mut Context<Self>) {
        self.darkmown_change(|t| t.trusted = true, cx);
    }

    fn darkmown_revoke(&mut self, cx: &mut Context<Self>) {
        self.darkmown_change(|t| t.trusted = false, cx);
    }

    /// Reset state, and Retry preview: every window showing this text
    /// rebuilds its frame, and recompiles after an error (`sync_darkmown`).
    fn darkmown_reset(&mut self, cx: &mut Context<Self>) {
        self.darkmown_change(|t| t.reset += 1, cx);
    }

    /// The panes: the source editor and the preview, side by side in Split.
    pub(super) fn render_darkmown(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = themes::palette(cx);
        let state = &self.darkmown;
        let text_hash = hash(&self.current_text(cx));
        let trusted = state.held == Some(text_hash) && text_trusted(text_hash, cx);
        // `.docs-darkmown-source .docs-textarea`: 24 px of padding, the
        // toolbar's font and size, 1.85 line height, no line numbers.
        let theme_font = cx.theme().font_family.clone();
        // The padding sits inside the pane so the two halves stay equal
        // (`minmax(0, 1fr)` twice), less the editor's own inset.
        let source = div().flex_1().min_w_0().h_full().bg(p.background).child(
            div()
                .size_full()
                .pl(px(24.) - super::doc_toolbar::EDITOR_INSET.0)
                .pr(px(24.) - super::doc_toolbar::EDITOR_INSET.1)
                .py(px(24.) - super::doc_toolbar::EDITOR_INSET.2)
                .child(
                Editor::new(&self.editor)
                    .bordered(false)
                    .h(relative(1.))
                    .font_family(super::doc_toolbar::font_family(&theme_font))
                    .text_size(px(super::doc_toolbar::font_size() * self.zoom))
                    .line_height(relative(1.85)),
            ),
        );

        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .px(px(7.))
                .py(px(5.))
                .rounded(px(6.))
                .border_1()
                .border_color(p.border)
                .text_size(px(11.))
                .whitespace_nowrap()
                .cursor_pointer()
                .when(primary, |d| d.bg(p.foreground).text_color(p.background).hover(|s| s.bg(p.muted)))
                .when(!primary, |d| d.bg(p.surface2).text_color(p.foreground).hover(|s| s.bg(p.accent)))
                .child(label)
        };
        let actions = if trusted {
            h_flex()
                .gap(px(4.))
                .child(button("wd-reset", "Reset state", false).on_click(cx.listener(|this, _, _, cx| this.darkmown_reset(cx))))
                .child(button("wd-revoke", "Revoke trust", false).on_click(cx.listener(|this, _, _, cx| this.darkmown_revoke(cx))))
        } else {
            h_flex().gap(px(4.)).child(button("wd-trust", "Trust this document", true).on_click(cx.listener(|this, _, _, cx| this.darkmown_trust(cx))))
        };
        let header = h_flex()
            .justify_between()
            .gap(px(8.))
            .px(px(14.))
            .pt(px(10.))
            .pb(px(8.))
            .bg(p.surface)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(11.)).line_height(px(17.6)).font_weight(FontWeight::BOLD).text_color(p.foreground).child("Document preview"))
                    .child(div().text_size(px(10.)).line_height(px(16.)).text_color(p.muted).child(if trusted { "Trusted · Edits revoke trust" } else { "Controls inactive" })),
            )
            .child(actions);
        let security = div()
            .px(px(14.))
            .pb(px(9.))
            .text_size(px(10.))
            .line_height(px(17.))
            .text_color(p.muted)
            .bg(p.surface)
            .border_b_1()
            .border_color(p.border)
            .child(if nightly() {
                "Local state only. Pictures come from this document\u{2019}s folder and links open in your browser. No network, accounts or persistent storage."
            } else {
                "Local state only. No network, files, accounts or persistent storage."
            });
        let bounds = state.bounds.clone();
        let frame = state.frame.clone();
        let waiting = state.compiled.as_ref().is_none_or(|(k, _)| *k != text_hash) && state.error.is_none();
        let body: AnyElement = if let Some(error) = &state.error {
            h_flex()
                .gap(px(12.))
                .px(px(20.))
                .py(px(10.))
                .text_size(px(12.))
                .line_height(px(19.2))
                .text_color(p.red)
                .bg(p.surface)
                .border_b_1()
                .border_color(p.border)
                .child(div().flex_1().child(error.clone()))
                .child(button("wd-retry", "Retry preview", false).on_click(cx.listener(|this, _, _, cx| this.darkmown_reset(cx))))
                .into_any_element()
        } else if waiting {
            div().p(px(30.)).text_color(p.muted).text_size(px(13.)).child("Building document preview…").into_any_element()
        } else {
            canvas(
                move |b, window, _| {
                    // The frame is shown in `sync_darkmown`, before a render,
                    // once it has bounds. The first bounds arrive after that
                    // render, so ask for one more: without it a preview that
                    // finished compiling between frames stayed blank until
                    // something else redrew the window.
                    let first = bounds.get().is_none();
                    bounds.set(Some(b));
                    if let Some(frame) = &frame {
                        let _ = frame.set_bounds(island_bounds(b));
                    }
                    if first {
                        window.refresh();
                    }
                },
                |_, _, _, _| {},
            )
            .flex_1()
            .w_full()
            .into_any_element()
        };
        if state.error.is_some() || waiting {
            state.bounds.set(None);
        }
        let preview = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .border_l_1()
            .border_color(p.border)
            .bg(p.background)
            .child(header)
            .child(security)
            .when(!state.warnings.is_empty(), |d| {
                d.child(
                    div().px(px(14.)).pt(px(10.)).pb(px(9.)).text_size(px(10.)).line_height(px(17.)).text_color(p.foreground).bg(p.surface).border_b_1().border_color(p.border).child(state.warnings.join(" ")),
                )
            })
            .child(body);
        // A plain flex row: its panes stretch to its height (h_flex would
        // centre them, and the preview's frame would get no height).
        let panes = div().flex().flex_row().w_full().flex_1().min_h_0().relative();
        let panes = match state.mode {
            Mode::Source => panes.child(source),
            Mode::Preview => panes.child(preview),
            Mode::Split => panes.child(source).child(preview),
        };
        // `TextDocumentEditor`'s row above the panes and the workspace's
        // `docs-status` below them.
        v_flex()
            .size_full()
            .bg(p.background)
            .child(self.text_toolbar(cx))
            .child(panes)
            .child(self.doc_status(cx))
            .into_any_element()
    }
}

/// Trust and Reset state shared between windows: two stand-in workspaces in
/// a headless GPUI app (no window, no web view).
#[cfg(test)]
mod tests {
    use super::{SharedTexts, hold};
    use gpui_kit::{AnyWeakEntity, AppContext as _};
    use gpui_scene::TestAppContext;

    struct StandIn;

    #[gpui_scene::test]
    fn trust_reset_and_revoke_reach_every_window_showing_the_text(cx: &mut TestAppContext) {
        let a = cx.update(|cx| cx.new(|_| StandIn));
        let b = cx.update(|cx| cx.new(|_| StandIn));
        let weak = |e: &gpui_kit::Entity<StandIn>| -> AnyWeakEntity { e.downgrade().into() };
        let mut texts = SharedTexts::default();
        let (mut held_a, mut held_b) = (None, None);
        // Both windows show text 1; Trust in A holds in B.
        assert_eq!(hold(&mut texts, &mut held_a, Some(1), weak(&a)), (false, 0));
        hold(&mut texts, &mut held_b, Some(1), weak(&b));
        texts.get_mut(&1).unwrap().trusted = true;
        assert_eq!(hold(&mut texts, &mut held_b, Some(1), weak(&b)), (true, 0));
        // Reset state in B reaches A.
        texts.get_mut(&1).unwrap().reset += 1;
        assert_eq!(hold(&mut texts, &mut held_a, Some(1), weak(&a)), (true, 1));
        // An edit in A: A's new text starts untrusted, B's text keeps trust.
        assert_eq!(hold(&mut texts, &mut held_a, Some(2), weak(&a)), (false, 0));
        assert_eq!(hold(&mut texts, &mut held_b, Some(1), weak(&b)), (true, 1));
        // Revoke in B, for every window showing text 1: A undoing back sees it untrusted.
        texts.get_mut(&1).unwrap().trusted = false;
        assert_eq!(hold(&mut texts, &mut held_a, Some(1), weak(&a)), (false, 1));
        // Trust again, then both windows leave: the trust ends with them,
        // and the text opens untrusted again, as one window always did.
        texts.get_mut(&1).unwrap().trusted = true;
        hold(&mut texts, &mut held_a, None, weak(&a));
        assert_eq!(hold(&mut texts, &mut held_b, Some(1), weak(&b)), (true, 1), "B still shows it");
        hold(&mut texts, &mut held_b, None, weak(&b));
        assert!(texts.is_empty());
        assert_eq!(hold(&mut texts, &mut held_a, Some(1), weak(&a)), (false, 0));
        // A closed window holds nothing: its trust goes with it.
        texts.get_mut(&1).unwrap().trusted = true;
        let gone = weak(&a);
        drop(a);
        cx.run_until_parked();
        assert!(gone.upgrade().is_none());
        assert_eq!(hold(&mut texts, &mut held_b, Some(1), weak(&b)), (false, 0));
    }
}
