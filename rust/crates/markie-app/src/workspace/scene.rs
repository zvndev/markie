//! Scene mode, for comparing screens in the background (docs/rust-port/SCREEN.md).
//!
//! Built only with `--features scene`. `MARKIE_RS_SCENE=<name>` opens the
//! window hidden, as an accessory app that never activates or takes key, puts
//! it in a named state from code (no clicks, no keys), and writes the frame
//! GPUI draws to `MARKIE_RS_SCENE_OUT` with `Window::render_to_image`. The
//! window server is never asked for pixels, so the window never has to be on
//! screen and nothing on Kirby's display moves. Then the app quits.
//!
//! - `MARKIE_RS_SCENE`: `doc`, `csv`, `share`, `office-cloud`, `servers`, `vault`, `browse`, `settings`, `palette`, `shortcuts`, `welcome`,
//!   `recent`, `launch`, `library`, `cloud`, `skills`, `history`, `nav`, `source` or `google`.
//! - `MARKIE_RS_SCENE_ARGS`: a JSON object for the scene (see each one below).
//! - `MARKIE_RS_SCENE_OUT`: the PNG to write.
//! - `MARKIE_RS_SCENE_THEME`: `light` (default) or `dark`.
//!
//! A scratch `MARKIE_RS_DATA_DIR` is required, so sessions stay in memory
//! and the Keychain is never read. Servers must be on localhost.
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use serde_json::Value;

use super::Workspace;
use super::chrome::ColorMode;

pub struct Spec {
    pub name: String,
    args: Value,
    out: PathBuf,
    dark: bool,
}

/// The scene named in the environment, when this launch is one.
pub fn from_env() -> Option<Spec> {
    let name = std::env::var("MARKIE_RS_SCENE").ok().filter(|n| !n.is_empty())?;
    if std::env::var_os("MARKIE_RS_DATA_DIR").is_none() {
        eprintln!("markie-rs scene: refusing without a scratch MARKIE_RS_DATA_DIR");
        std::process::exit(2);
    }
    let args = std::env::var("MARKIE_RS_SCENE_ARGS").ok().and_then(|a| serde_json::from_str(&a).ok()).unwrap_or(Value::Null);
    let out = std::env::var_os("MARKIE_RS_SCENE_OUT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(format!("{name}.png")));
    let dark = std::env::var("MARKIE_RS_SCENE_THEME").is_ok_and(|t| t == "dark");
    for key in ["origin", "second_origin"] {
        if let Some(origin) = args.get(key).and_then(Value::as_str)
            && !is_local(origin)
        {
            eprintln!("markie-rs scene: {key} must be a localhost address");
            std::process::exit(2);
        }
    }
    Some(Spec { name, args, out, dark })
}

fn is_local(origin: &str) -> bool {
    url::Url::parse(origin).ok().is_some_and(|u| matches!(u.host_str(), Some("localhost") | Some("127.0.0.1")))
}

fn arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Run the scene: set it up, wait until it is ready and settled, draw, save, quit.
pub fn start(spec: Spec, handle: AnyWindowHandle, workspace: Entity<Workspace>, cx: &mut App) {
    let started = Instant::now();
    cx.spawn(async move |cx| {
        let executor = cx.background_executor().clone();
        let timer = |ms: u64| executor.timer(Duration::from_millis(ms));
        // Let the first frames lay out and the document load.
        timer(400).await;
        #[cfg(target_os = "macos")]
        if spec.name == "typing" {
            typing_scene(&spec, handle, &workspace, cx).await;
            return;
        }
        let _ = cx.update_window(handle, |_, window, cx| {
            workspace.update(cx, |ws, cx| {
                ws.pick_color_mode(if spec.dark { ColorMode::Dark } else { ColorMode::Light }, window, cx);
            });
        });
        // Any scene: `style` (a Markdown style preset id, or a whole style
        // store as JSON), `template` (a colour template id) and `code_font`
        // (this computer's code font), applied the way Settings applies them.
        let _ = cx.update_window(handle, |_, window, cx| {
            if let Some(id) = spec.args.get("template").and_then(Value::as_str) {
                crate::themes::apply(id, Some(window), cx);
            }
            if let Some(style) = spec.args.get("style") {
                let store = crate::themes::store(cx);
                let styles = match style {
                    Value::String(id) => store.style_store().choose(id),
                    other => markie_core::markdown_style::sanitize_store(other).unwrap_or_default(),
                };
                crate::themes::apply_store(store.with_style_store(styles), Some(window), cx);
            }
            if let Some(font) = spec.args.get("code_font").and_then(Value::as_str) {
                crate::themes::set_own_code_font(font, Some(window), cx);
            }
            workspace.update(cx, |_, cx| cx.notify());
        });
        if let Some(token) = spec.args.get("token").and_then(Value::as_str) {
            let token = token.to_string();
            let _ = cx.update(|cx| {
                if let Some(store) = super::account::AccountStore::global(cx) {
                    store.update(cx, |s, cx| s.scene_sign_in(&token, cx));
                }
            });
        }
        let mut step = 0usize;
        let deadline = Duration::from_secs(spec.args.get("timeout").and_then(Value::as_u64).unwrap_or(30));
        loop {
            timer(150).await;
            let done = cx
                .update_window(handle, |_, window, cx| {
                    let done = workspace.update(cx, |ws, cx| ws.scene_step(&spec, &mut step, window, cx));
                    // A hidden window gets no frames of its own: draw here so
                    // images and other loads a frame starts can finish.
                    window.draw(cx).clear(cx);
                    done
                })
                .unwrap_or(true);
            if done {
                break;
            }
            if started.elapsed() > deadline {
                eprintln!("markie-rs scene: {} not ready after {:?} (step {step}); drawing what is there", spec.name, deadline);
                break;
            }
        }
        if spec.name == "csv" && spec.args.get("bench").and_then(Value::as_bool).unwrap_or(false) {
            csv_bench(handle, &workspace, cx);
        }
        if spec.name == "recent" && spec.args.get("bench").and_then(Value::as_bool).unwrap_or(false) {
            recent_bench(handle, &workspace, &executor, cx).await;
        }
        if spec.name == "doc" && spec.args.get("bench").and_then(Value::as_bool).unwrap_or(false) {
            doc_bench(handle, &workspace, &executor, cx).await;
        }
        // Settle: text inputs, images and async answers.
        for _ in 0..4 {
            timer(spec.args.get("settle").and_then(Value::as_u64).unwrap_or(700) / 4).await;
            let _ = cx.update_window(handle, |_, window, cx| window.draw(cx).clear(cx));
        }
        let image = cx.update_window(handle, |_, window, cx| {
            window.refresh();
            let clear = window.draw(cx);
            clear.clear(cx);
            window.render_to_image()
        });
        // `report: true` on a document: each table's geometry and anything
        // that disagrees (markie-editor `table_report`).
        if spec.name == "doc" && spec.args.get("report").and_then(Value::as_bool).unwrap_or(false) {
            let _ = cx.update(|cx| {
                for line in workspace.read(cx).rich.read(cx).table_report() {
                    eprintln!("markie-rs scene: {line}");
                }
            });
        }
        let code = match image {
            Ok(Ok(img)) => match img.save(&spec.out) {
                Ok(()) => {
                    eprintln!("markie-rs scene: wrote {} ({}x{})", spec.out.display(), img.width(), img.height());
                    0
                }
                Err(e) => {
                    eprintln!("markie-rs scene: could not write {}: {e}", spec.out.display());
                    1
                }
            },
            Ok(Err(e)) => {
                eprintln!("markie-rs scene: render failed: {e}");
                1
            }
            Err(e) => {
                eprintln!("markie-rs scene: window gone: {e}");
                1
            }
        };
        let _ = cx.update(|cx| {
            crate::instance::release(&markie_core::paths::data_dir());
            cx.quit();
        });
        std::process::exit(code);
    })
    .detach();
}

/// Exercise AppKit's actual text client in this never-shown window. No
/// system events, pasteboard or application activation.
#[cfg(target_os = "macos")]
async fn typing_scene(spec: &Spec, handle: AnyWindowHandle, ws: &Entity<Workspace>, cx: &mut AsyncApp) {
    use objc2::{runtime::NSObjectProtocol, sel};
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSView};
    use objc2_foundation::{NSPoint, NSString};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let ext = super::file_ops::WRITING_TYPES.iter().map(|item| item.2)
        .chain(super::file_ops::DATA_TYPES.iter().map(|item| item.2))
        .find(|&s| s == arg(&spec.args, "ext")).expect("choose a document extension");
    let native = cx.update_window(handle, |_, window, _| {
        let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).unwrap().as_raw() else { panic!() };
        // SAFETY: GPUI owns the live view on this main thread.
        unsafe { handle.ns_view.cast::<NSView>().as_ref() }.window().unwrap()
    }).unwrap();
    assert!(!native.isVisible() && !native.isKeyWindow());
    // Releasing a real native field can leave NSWindow itself as the
    // responder. Check both sides: preserve the field, then repair the
    // orphaned keyboard without requiring a click inside a new document.
    if spec.args["lost"] == true {
        let field = objc2_app_kit::NSTextView::new(objc2::MainThreadMarker::new().unwrap());
        native.contentView().unwrap().addSubview(&field);
        assert!(native.makeFirstResponder(Some(&field)));
        cx.update_window(handle, |_, window, _| super::native_input::restore_if_unclaimed(window)).unwrap();
        let field_responder: &objc2_app_kit::NSResponder = &field;
        assert!(std::ptr::eq(&*native.firstResponder().unwrap(), field_responder));
        assert!(native.makeFirstResponder(None));
        field.removeFromSuperview();
    }
    let before = native.firstResponder().map(|r| r.class().name().to_string_lossy().into_owned());
    if spec.args["startup"] != true {
        cx.update_window(handle, |_, window, cx| {
            ws.update(cx, |ws, cx| ws.create_document(ext, window, cx));
        }).unwrap();
    }
    for _ in 0..3 {
        cx.background_executor().timer(Duration::from_millis(50)).await;
        cx.update_window(handle, |_, window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        }).unwrap();
    }
    let responder = native.firstResponder().unwrap();
    let ready = responder.respondsToSelector(sel!(insertText:replacementRange:));
    eprintln!("markie-rs scene: {ext}: before={before:?} after={:?} text client={ready}", responder.class().name());
    if ready {
        // Exercise AppKit's key dispatch in-process. Never post to the
        // event queue, which could reach another window or application.
        for (letter, key) in [("t", 17), ("y", 16), ("p", 35), ("e", 14)] {
            let text = NSString::from_str(letter);
            let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                NSEventType::KeyDown, NSPoint::default(), NSEventModifierFlags::empty(), 0., native.windowNumber(), None, &text, &text, false, key,
            ).unwrap();
            native.sendEvent(&event);
        }
    }
    let ok = cx.update(|cx| {
        let workspace = ws.read(cx);
        match workspace.doc.as_ref().map(|d| &d.kind) {
            Some(super::DocKind::Office(doc)) => !doc.view.read(cx).editor.find_text("type").is_empty(),
            _ => workspace.current_text(cx) == "type",
        }
    });
    assert!(!native.isVisible() && !native.isKeyWindow());
    eprintln!("markie-rs scene: {ext}: typed={ok}");
    crate::instance::release(&markie_core::paths::data_dir());
    std::process::exit(if ok { 0 } else { 1 });
}

impl Workspace {
    /// One step of the scene; true once it is ready to draw. `step` counts
    /// stages that must happen once, in order.
    fn scene_step(&mut self, spec: &Spec, step: &mut usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let args = &spec.args;
        let user = super::account::signed_in_user(cx);
        let wants_session = args.get("token").is_some();
        match spec.name.as_str() {
            // The file on the command line. Optional: `zoom` (1.25), `width` (a
            // page width step: 768, 900, 1040, 1200 or 1600), `font` (a toolbar
            // font id, "system" is Theme font), `size` (the document's size)
            // and `panel: "skills"` (the left panel open, so the page is
            // narrower), set through the functions the toolbar and rail call.
            "doc" => {
                if self.doc.is_none() {
                    return false;
                }
                if *step == 0 {
                    *step = 1;
                    if let Some(z) = args.get("zoom").and_then(Value::as_f64) {
                        self.set_zoom(z as f32, cx);
                    }
                    if let Some(w) = args.get("width").and_then(Value::as_f64) {
                        self.set_width_step(w as f32, cx);
                    }
                    if arg(args, "panel") == "skills" {
                        self.shell.skills_enabled = true;
                        self.select_view(super::rail::LeftView::Skills, cx);
                    }
                    let font = arg(args, "font").to_string();
                    let size = args.get("size").and_then(Value::as_f64).map(|s| s as f32);
                    self.sync_rich_appearance(cx);
                    self.rich.update(cx, |r, cx| r.scene_doc_font(&font, size, cx));
                    return false;
                }
                true
            }
            // The file passed on the command line, live: MARKIE_RS_TEST_SESSION
            // binds it to a shared document on the scratch server. Ready once
            // the room is claimed and a few frames have settled the banner.
            "live" => {
                if !self.live_active() {
                    return false;
                }
                *step += 1;
                *step > 6
            }
            // Settings › Appearance, with the Markdown style section. `editor: true`
            // opens the style editor, `group` one of its elements ("tables"),
            // `edit` changes choices first ({"tableStyle": "zebra"}), and
            // `face` opens a font menu ("body", "heading", "code").
            "style-settings" => {
                if *step == 0 {
                    self.open_settings(super::overlay::SettingsSection::Appearance, window, cx);
                    if let Some(edit) = args.get("edit").and_then(Value::as_object) {
                        let choices: Vec<(&str, &str)> = edit.iter().filter_map(|(k, v)| Some((k.as_str(), v.as_str()?))).collect();
                        let store = crate::themes::store(cx);
                        crate::themes::apply_store(store.with_style_store(store.style_store().edit(&choices, &[])), Some(window), cx);
                    }
                    self.scene_style(args.get("editor").and_then(Value::as_bool).unwrap_or(false), arg(args, "group"), arg(args, "face"));
                    cx.notify();
                    *step = 1;
                    return false;
                }
                *step += 1;
                // A few frames, so every sample view has measured itself.
                *step > 6
            }
            // {text?: true, …}: the CSV or TSV passed on the command line as its
            // table, in the state `CsvTable::scene` reads from the other args,
            // or as its text. `bench: true` then times a large file (below).
            "csv" => {
                if !self.is_csv_doc() {
                    return false;
                }
                if *step == 0 {
                    self.csv.update(cx, |table, cx| table.scene(args, window, cx));
                    if args.get("text").and_then(Value::as_bool).unwrap_or(false) {
                        self.set_mode(super::Mode::Source, window, cx);
                    }
                    *step = 1;
                    return false;
                }
                true
            }
            // {origin, token, doc_id, file_name?, pending?: [..], query?, role?: "editor", menu?: "role" | "general"}
            "share" => {
                if *step == 0 {
                    let Some(user) = user else { return false };
                    let Some(store) = super::account::AccountStore::global(cx) else { return false };
                    let Some((_, client)) = store.read(cx).backend() else { return false };
                    let name = args.get("file_name").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| {
                        self.doc.as_ref().and_then(|d| d.path.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into())
                    });
                    let account = Arc::new(super::collab::CloudAccount { client: Arc::new(client), user });
                    let doc = super::collab::CloudDoc { account, doc_id: arg(args, "doc_id").to_string(), name: name.clone() };
                    let body = self.current_text(cx);
                    self.share_open_ready(doc, name, body, window, cx);
                    *step = 1;
                    return false;
                }
                if *step == 1 {
                    if !self.scene_share_loaded() {
                        return false;
                    }
                    let pending: Vec<String> = args.get("pending").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
                    self.scene_share_fill(&pending, arg(args, "query"), arg(args, "role") == "editor", arg(args, "menu"), window, cx);
                    // `look: "on"`: turn on "Readers see my look", as its button does.
                    if arg(args, "look") == "on" {
                        self.share_set_look(true, cx);
                    }
                    *step = 2;
                    return false;
                }
                if arg(args, "look") == "on" && !self.scene_share_look_pinned() {
                    return false;
                }
                true
            }
            // {origin, token}: the open office file's cloud dialog.
            "office-cloud" => {
                if wants_session && user.is_none() {
                    return false;
                }
                if *step == 0 {
                    if self.doc.is_none() {
                        return false;
                    }
                    self.show_office_upload(window, cx);
                    *step = 1;
                    return false;
                }
                let upload = args.get("upload").and_then(Value::as_bool).unwrap_or(false);
                let mut uploaded = *step >= 2;
                let done = self.scene_office_settled(upload, &mut uploaded, window, cx);
                if uploaded {
                    *step = 2;
                }
                done
            }
            // {origin?, token?, second_origin, email, password}: Settings ›
            // Advanced with the second server added and signed in, by the
            // same calls the Add and Sign in buttons make.
            "servers" => {
                if wants_session && user.is_none() {
                    return false;
                }
                self.scene_servers(args, step, window, cx)
            }
            // Settings › Files › Google Docs (workspace/google_docs.rs).
            "google" => self.scene_google(args, step, window, cx),
            // {recents}: the Library panel's Recent list over the open file.
            "library" => {
                if *step == 0 {
                    self.scene_seed_recents(args, cx);
                    if !(self.shell.panel_open && self.shell.view == super::rail::LeftView::Library) {
                        self.select_view(super::rail::LeftView::Library, cx);
                    }
                    *step = 1;
                    return false;
                }
                self.shell.recent.total() >= args.get("recents").and_then(Value::as_array).map_or(0, Vec::len)
            }
            // {recents, …}: what a launch with no file shows, after the first
            // one: the Recent page. See `scene_recent` for the other args.
            "launch" | "recent" => {
                if *step == 0 {
                    self.scene_seed_recents(args, cx);
                }
                self.scene_recent(args, step, spec.name == "launch", window, cx)
            }
            // {token?, recents?, sync?: [paths], snapshots?: [paths], min_docs?,
            //  second_origin?, email?, password?}: the Cloud page. `sync` turns
            // sync on for local files first; `second_origin` adds and signs in
            // to a second server through Settings, then closes Settings.
            "cloud" => {
                if wants_session && user.is_none() {
                    return false;
                }
                self.scene_cloud(args, step, window, cx)
            }
            // {state, touch_id?}: the vault page, see `VaultPage::scene_step`.
            "vault" => self.scene_vault(args, step, window, cx),
            // {state?, filter?, type?, open?: [..], ...}: Browse, see `scene_browse`.
            "browse" => self.scene_browse(args, step, window, cx),
            // {state, roots?, tap?}: "Bring your documents", see `scene_bring`.
            "bring" => self.scene_bring(args, step, window, cx),
            // {folders, recents?, select?, drop?, menu?, confirm?, moveto?,
            //  rename?, auto?, filter?}: the Projects tab, see `scene_projects`.
            "projects" => {
                if *step == 0 {
                    self.scene_seed_recents(args, cx);
                }
                self.scene_projects(args, step, window, cx)
            }
            // {width?, filter?, ...}: the Skills panel, see `scene_skills`.
            "skills" => {
                if *step == 0 {
                    if let Some(width) = args.get("width").and_then(Value::as_f64) {
                        self.shell.panel_width = width as f32;
                    }
                    // The panel is off by default (Settings › Agents).
                    self.shell.skills_enabled = true;
                    if !(self.shell.panel_open && self.shell.view == super::rail::LeftView::Skills) {
                        self.select_view(super::rail::LeftView::Skills, cx);
                    }
                    self.prepare_skills(window, cx);
                    *step = 1;
                    return false;
                }
                self.scene_skills(args, step, window, cx)
            }
            // {versions: [{iso, text, author?, agent?, name?}], select?, expand?,
            //  highlight?, named?, menu?}: the History page for the file passed
            //  on the command line, see `scene_history`.
            "history" => self.scene_history(args, step, window, cx),
            // {open: [paths], back?: n, page?: "recent"}: places visited in
            // order after the file on the command line, then Back n times;
            // see `scene_nav`.
            "nav" => self.scene_nav(args, step, window, cx),
            // {ops: [...]}: Source mode on the file passed on the command
            // line, the CodeMirror keys run in order; see `scene_source`.
            "source" => self.scene_source(args, step, window, cx),
            // {section: "account" | "appearance" | "files" | "agents" | "advanced",
            //  skills?: true}: a Settings tab as its tab opens it. `skills`
            //  turns on the Skills panel first, as the Agents switch does.
            "settings" => {
                if *step == 0 {
                    use super::overlay::SettingsSection as S;
                    if args.get("skills").and_then(Value::as_bool).unwrap_or(false) {
                        self.set_skills_enabled(true, cx);
                    }
                    let section = match arg(args, "section") {
                        "appearance" => S::Appearance,
                        "files" => S::Files,
                        "agents" => S::Agents,
                        "advanced" => S::Advanced,
                        _ => S::Account,
                    };
                    self.open_settings(section, window, cx);
                    *step = 1;
                    return false;
                }
                *step += 1;
                *step > 6
            }
            // {query?}: the command palette, with words typed in its field.
            "palette" => {
                if *step == 0 {
                    window.dispatch_action(Box::new(crate::actions::CommandPalette), cx);
                    *step = 1;
                    return false;
                }
                if *step == 1 {
                    let query = arg(args, "query").to_string();
                    if !query.is_empty() {
                        self.scene_palette_type(&query, window, cx);
                    }
                }
                *step += 1;
                *step > 6
            }
            // The keyboard shortcuts sheet, as ⌘/ opens it.
            "shortcuts" => {
                if *step == 0 {
                    window.dispatch_action(Box::new(crate::actions::ShowShortcuts), cx);
                    *step = 1;
                    return false;
                }
                *step += 1;
                *step > 6
            }
            // A first launch with no file: the welcome document. Needs an
            // empty scratch data folder.
            "welcome" => {
                if self.doc.is_none() {
                    return false;
                }
                *step += 1;
                *step > 6
            }
            other => {
                eprintln!("markie-rs scene: unknown scene {other}");
                true
            }
        }
    }

    /// `recents: [{path, hours_ago, star?}]` into the scratch registry, as if
    /// each had been opened then. A path with no file is a missing row.
    fn scene_seed_recents(&mut self, args: &Value, cx: &mut Context<Self>) {
        let Some(reg) = self.registry.clone() else { return };
        let now = markie_core::clock::now_ms();
        for row in args.get("recents").and_then(Value::as_array).into_iter().flatten() {
            let path = PathBuf::from(arg(row, "path"));
            let hours = row.get("hours_ago").and_then(Value::as_f64).unwrap_or(0.);
            let _ = reg.track_opened_at(&path, &markie_core::clock::iso(now - (hours * 3_600_000.) as i64));
            if row.get("star").and_then(Value::as_bool).unwrap_or(false) {
                let _ = reg.set_star(&path, "file");
            }
        }
        self.refresh_lists(cx);
    }

    fn scene_cloud(&mut self, args: &Value, step: &mut usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use super::rail::LeftView;
        let paths = |key: &str| -> Vec<PathBuf> { args.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(PathBuf::from)).collect()).unwrap_or_default() };
        // 0..=9: the second server, through the Servers setting's own steps.
        if *step < 10 {
            if args.get("second_origin").is_none() {
                *step = 10;
            } else if self.scene_servers(args, step, window, cx) {
                self.close_dialog(window, cx);
                *step = 10;
            }
            return false;
        }
        match *step {
            10 => {
                self.scene_seed_recents(args, cx);
                for path in paths("sync") {
                    self.cloud_text(path, super::cloud::TextAction::Enable, None, cx);
                }
                *step = 11;
                false
            }
            11 => {
                if !paths("sync").iter().all(|p| self.cloud.badge(p) == Some("Synced")) {
                    return false;
                }
                let Some(scope) = self.cloud.selected_scope() else {
                    *step = 13;
                    return false;
                };
                let files: Vec<(String, Vec<u8>)> = paths("snapshots")
                    .iter()
                    .filter_map(|p| Some((p.file_name()?.to_string_lossy().into_owned(), std::fs::read(p).ok()?)))
                    .collect();
                *step = 12;
                cx.spawn(async move |this, cx| {
                    let _ = super::cloud::network(async move {
                        let platform = markie_cloud::platform::PlatformClient(&scope.client);
                        for (name, bytes) in &files {
                            let _ = platform.upload(name, bytes, None, None).await;
                        }
                    })
                    .await;
                    let _ = this.update(cx, |this, cx| {
                        this.scene_cloud_uploaded = true;
                        cx.notify();
                    });
                })
                .detach();
                false
            }
            12 => {
                if self.scene_cloud_uploaded {
                    *step = 13;
                }
                false
            }
            13 => {
                if !(self.shell.panel_open && self.shell.view == LeftView::Cloud) {
                    self.select_view(LeftView::Cloud, cx);
                }
                self.refresh_cloud(false, cx);
                *step = 14;
                false
            }
            _ => {
                let Some(scope) = self.cloud.selected_scope() else { return true };
                if self.cloud.checking {
                    return false;
                }
                let want = args.get("min_docs").and_then(Value::as_u64).unwrap_or(0) as usize;
                let ready = self.cloud.listing(&scope).is_some_and(|l| {
                    l.docs.as_ref().is_some_and(|d| d.len() >= want) && (l.shared_by_me.is_some() || l.shared_by_me_error)
                });
                if !ready {
                    // A listing taken before the sync finished: ask again.
                    self.refresh_cloud(false, cx);
                    return false;
                }
                let requests = args.get("min_requests").and_then(Value::as_u64).unwrap_or(0) as usize;
                if !self.collab.people.as_ref().is_some_and(|p| p.requests.len() >= requests) {
                    return false;
                }
                // Thumbnails: the saved ones read, the rest fetched.
                if !self.shell.cloud_previews_loaded || self.shell.previews.busy() {
                    return false;
                }
                if *step == 14 {
                    // {requests_open?, view?: "list", sources?: ["with-me"], filter?: words, menu?: "area" | "type" | "sort" | "row", cursor?: n}
                    if args.get("requests_open").and_then(Value::as_bool).unwrap_or(false)
                        && let Some(people) = self.collab.people.as_mut()
                    {
                        people.open = true;
                    }
                    self.shell.cloud_grid.view = if arg(args, "view") == "list" { super::doc_grid::GridView::List } else { super::doc_grid::GridView::Grid };
                    let sources: Vec<String> = args.get("sources").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
                    self.cloud.sources = super::cloud_page::sources_from_setting(serde_json::to_string(&sources).ok().as_deref());
                    // `filter`: words in the search box, as if typed there.
                    if let Some(filter) = args.get("filter").and_then(Value::as_str) {
                        self.cloud_search.update(cx, |s, cx| s.set_value(filter, window, cx));
                    }
                    self.scene_cloud_menu(arg(args, "menu"), window, cx);
                    // `select: [n, …]`: cards picked, as on the Recent page.
                    let picks: Vec<u64> = args.get("select").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
                    self.scene_cloud_select(&picks, window, cx);
                    *step = 15;
                    cx.notify();
                    return false;
                }
                true
            }
        }
    }
}

fn stats(label: &str, frames: &[f64]) {
    let mut sorted = frames.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mean = frames.iter().sum::<f64>() / frames.len().max(1) as f64;
    let over = frames.iter().filter(|f| **f > 1000. / 60.).count();
    eprintln!(
        "markie-recent-bench {label} mean {mean:.3} median {:.3} p95 {:.3} max {:.3} frames_over_16.7ms {over} of {}",
        sorted[sorted.len() / 2],
        sorted[sorted.len() * 95 / 100],
        sorted[sorted.len() - 1],
        frames.len()
    );
}

/// The Recent page with many documents (docs/rust-port/PERF.md): opening it
/// with nothing cached, then scrolling the page and a card's preview. Each
/// frame figure is main-thread time to draw the frame: render, layout and
/// paint, live previews included. The window is hidden, so presenting the
/// frame on the GPU is not in it.
async fn recent_bench(handle: AnyWindowHandle, workspace: &Entity<Workspace>, executor: &BackgroundExecutor, cx: &mut AsyncApp) {
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.;
    let frame = |window: &mut Window, cx: &mut App| window.draw(cx).clear(cx);
    // Open with nothing cached: away from the page, every thumbnail and
    // live view dropped, then back.
    let t = Instant::now();
    let first = cx
        .update_window(handle, |_, window, cx| {
            workspace.update(cx, |ws, cx| ws.scene_bench_reset(cx));
            frame(window, cx);
            let t = Instant::now();
            workspace.update(cx, |ws, cx| ws.show_recent_page(cx));
            frame(window, cx);
            ms(t)
        })
        .unwrap_or(0.);
    // Then frames as the screen's thumbnails land, until none on screen is owed.
    let mut opening = Vec::new();
    loop {
        executor.timer(Duration::from_millis(8)).await;
        let (cost, done) = cx
            .update_window(handle, |_, window, cx| {
                let t = Instant::now();
                frame(window, cx);
                (ms(t), workspace.read(cx).scene_bench_settled())
            })
            .unwrap_or((0., true));
        opening.push(cost);
        if done || t.elapsed() > Duration::from_secs(20) {
            break;
        }
    }
    let _ = cx.update_window(handle, |_, _, cx| {
        let ws = workspace.read(cx);
        eprintln!("markie-recent-bench documents {}", ws.shell.recent.hits().len());
        eprintln!("markie-recent-bench open_first_frame_ms {first:.2}");
        eprintln!("markie-recent-bench open_to_screen_previews_ms {:.1} ({} frames)", ms(t), opening.len());
    });
    stats("open_frames_ms", &opening);
    // The page: 600 frames 40 points apart, down and back up, as a trackpad
    // scrolls; thumbnails off screen fill in as they come near.
    // The page: a trackpad gesture that starts in the page's margin and runs
    // down across the cards, 300 events 40 points apart, then one back up.
    // Real wheel events, through the window: the grid's router, the latch
    // and the page's own scroll, as a person's would go.
    let wheel = |at: Point<Pixels>, dy: f32, phase: TouchPhase| {
        PlatformInput::Scroll(ScrollEvent { position: at, delta: ScrollDelta::Pixels(point(px(0.), px(dy))), modifiers: Modifiers::default(), touch_phase: phase, source: ScrollSource::Pointer })
    };
    let (margin, across) = cx
        .update_window(handle, |_, _, cx| {
            let port = workspace.read(cx).shell.recent_grid.scroll.bounds();
            (point(port.left() + px(6.), port.center().y), point(port.left() + px(120.), port.center().y))
        })
        .unwrap_or_default();
    let page_y = |cx: &mut AsyncApp| cx.update_window(handle, |_, _, cx| f32::from(workspace.read(cx).shell.recent_grid.scroll.offset().y)).unwrap_or(0.);
    let previews = |cx: &mut AsyncApp| cx.update_window(handle, |_, _, cx| workspace.read(cx).shell.recent_grid.scrolls.borrow().offsets.values().sum::<f32>()).unwrap_or(0.);
    let (page_before, previews_before) = (page_y(cx), previews(cx));
    let mut frames = Vec::new();
    for (sign, phase_start) in [(-1., margin), (1., margin)] {
        let _ = cx.update_window(handle, |_, window, cx| {
            window.dispatch_event(wheel(phase_start, 0., TouchPhase::Started), cx);
            frame(window, cx);
        });
        for i in 0..300 {
            let cost = cx
                .update_window(handle, |_, window, cx| {
                    let t = Instant::now();
                    window.dispatch_event(wheel(across, sign * 40., if i == 299 { TouchPhase::Ended } else { TouchPhase::Moved }), cx);
                    frame(window, cx);
                    ms(t)
                })
                .unwrap_or(0.);
            frames.push(cost);
            if i % 30 == 29 {
                executor.timer(Duration::from_millis(4)).await;
            }
        }
        if sign < 0. {
            eprintln!("markie-recent-bench page_gesture_moved_page_px {:.0} moved_previews_px {:.0}", page_before - page_y(cx), previews(cx) - previews_before);
        }
    }
    stats("page_scroll_frame_ms", &frames);
    // One card's preview: a gesture that starts over it, down to its end
    // and on, then back up.
    let target = cx
        .update_window(handle, |_, _, cx| {
            let ws = workspace.read(cx);
            let port = ws.shell.recent_grid.scroll.bounds();
            let scrolls = ws.shell.recent_grid.scrolls.borrow();
            scrolls.cards.values().filter(|c| c.max > 120.).filter_map(|c| c.hitbox.as_ref().map(|h| h.bounds.center())).find(|at| port.contains(at))
        })
        .ok()
        .flatten();
    if let Some(at) = target {
        let (page_before, previews_before) = (page_y(cx), previews(cx));
        let mut frames = Vec::new();
        for sign in [-1., 1.] {
            let _ = cx.update_window(handle, |_, window, cx| {
                window.dispatch_event(wheel(at, 0., TouchPhase::Started), cx);
                frame(window, cx);
            });
            for _ in 0..100 {
                let cost = cx
                    .update_window(handle, |_, window, cx| {
                        let t = Instant::now();
                        window.dispatch_event(wheel(at, sign * 12., TouchPhase::Moved), cx);
                        frame(window, cx);
                        ms(t)
                    })
                    .unwrap_or(0.);
                frames.push(cost);
            }
            if sign < 0. {
                eprintln!("markie-recent-bench preview_gesture_moved_preview_px {:.0} moved_page_px {:.0} (handed to the page at its end)", previews(cx) - previews_before, page_before - page_y(cx));
            }
        }
        stats("preview_scroll_frame_ms", &frames);
    }
    let _ = cx.update_window(handle, |_, _, cx| {
        let ws = workspace.read(cx);
        eprintln!("markie-recent-bench live_views {} (cap {})", ws.shell.recent_minis.borrow().len(), super::doc_mini::MAX_LIVE);
    });
    let rss = std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().ok().and_then(|o| String::from_utf8(o.stdout).ok()).and_then(|s| s.trim().parse::<f64>().ok());
    if let Some(kb) = rss {
        eprintln!("markie-recent-bench rss_mb {:.0}", kb / 1024.);
    }
}

/// The 100,000-row measurement (docs/rust-port/PERF.md), on the open CSV.
/// Each figure is main-thread time from the action to the end of the frame
/// it causes: the model's work, render, layout and paint. The window is
/// hidden, so presenting the frame on the GPU is not in it.
fn csv_bench(handle: AnyWindowHandle, workspace: &Entity<Workspace>, cx: &mut AsyncApp) {
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.;
    let _ = cx.update_window(handle, |_, window, cx| {
        let (table, path) = {
            let ws = workspace.read(cx);
            (ws.csv.clone(), ws.doc.as_ref().map(|d| d.path.clone()))
        };
        let Some(path) = path else { return };
        let frame = |window: &mut Window, cx: &mut App| window.draw(cx).clear(cx);
        let median = |mut samples: Vec<f64>| {
            samples.sort_by(f64::total_cmp);
            samples[samples.len() / 2]
        };
        // Open: the file read, decoded, parsed and laid out, to the first frame with its cells.
        let mut opens = Vec::new();
        for _ in 0..7 {
            let t = Instant::now();
            workspace.update(cx, |ws, cx| ws.open_path(&path, window, cx));
            frame(window, cx);
            opens.push(ms(t));
        }
        let rows = table.read(cx).shown_rows();
        eprintln!("markie-csv-bench rows {rows}");
        eprintln!("markie-csv-bench open_to_first_cells_ms median {:.2} min {:.2} max {:.2}", median(opens.clone()), opens.iter().copied().fold(f64::MAX, f64::min), opens.iter().copied().fold(0., f64::max));
        let timed = |steps: &[&str], window: &mut Window, cx: &mut App| {
            let mut samples = Vec::new();
            for _ in 0..7 {
                for step in steps {
                    let t = Instant::now();
                    table.update(cx, |table, cx| table.bench_step(step, cx));
                    frame(window, cx);
                    samples.push(ms(t));
                }
            }
            samples
        };
        for (label, steps) in [
            ("sort_number_ms", &["sort-number-asc", "sort-number-desc"][..]),
            ("sort_text_ms", &["sort-text-asc", "sort-text-desc"][..]),
        ] {
            let samples = timed(steps, window, cx);
            eprintln!("markie-csv-bench {label} median {:.2} min {:.2} max {:.2}", median(samples.clone()), samples.iter().copied().fold(f64::MAX, f64::min), samples.iter().copied().fold(0., f64::max));
        }
        table.update(cx, |table, cx| table.bench_step("sort-off", cx));
        frame(window, cx);
        let mut filters = Vec::new();
        for _ in 0..7 {
            let t = Instant::now();
            table.update(cx, |table, cx| table.bench_step("filter", cx));
            frame(window, cx);
            filters.push(ms(t));
            table.update(cx, |table, cx| table.bench_step("filter-off", cx));
            frame(window, cx);
        }
        eprintln!("markie-csv-bench filter_ms median {:.2} min {:.2} max {:.2}", median(filters.clone()), filters.iter().copied().fold(f64::MAX, f64::min), filters.iter().copied().fold(0., f64::max));
        // Scroll: 600 frames, 240 points apart, through the whole file.
        let mut frames = Vec::new();
        for _ in 0..600 {
            let t = Instant::now();
            table.update(cx, |table, cx| table.bench_step("scroll", cx));
            frame(window, cx);
            frames.push(ms(t));
        }
        let mut sorted = frames.clone();
        sorted.sort_by(f64::total_cmp);
        let mean = frames.iter().sum::<f64>() / frames.len() as f64;
        let over = frames.iter().filter(|f| **f > 1000. / 60.).count();
        eprintln!(
            "markie-csv-bench scroll_frame_ms mean {mean:.3} median {:.3} p95 {:.3} max {:.3} frames_over_16.7ms {over} of {}",
            sorted[sorted.len() / 2],
            sorted[sorted.len() * 95 / 100],
            sorted[sorted.len() - 1],
            frames.len()
        );
        table.update(cx, |table, cx| table.bench_step("top", cx));
    });
}

fn spread(label: &str, samples: &[f64]) {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len().max(1);
    let mean = samples.iter().sum::<f64>() / n as f64;
    let over = samples.iter().filter(|f| **f > 1000. / 60.).count();
    eprintln!(
        "markie-doc-bench {label} mean {mean:.3} median {:.3} p95 {:.3} max {:.3} over_16.7ms {over} of {}",
        sorted.get(n / 2).copied().unwrap_or(0.),
        sorted.get(n * 95 / 100).copied().unwrap_or(0.),
        sorted.last().copied().unwrap_or(0.),
        samples.len()
    );
}

/// Editors 7.9 (docs/rust-port/PERF.md): a large document in Source. Run on
/// a throwaway copy, since it saves. Each figure is main-thread time from the
/// action to the end of the frame it causes; the window is hidden, so the GPU
/// presenting the frame is not in it. Keystrokes and wheel events go through
/// the window as a person's would.
async fn doc_bench(handle: AnyWindowHandle, workspace: &Entity<Workspace>, executor: &BackgroundExecutor, cx: &mut AsyncApp) {
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.;
    let frame = |window: &mut Window, cx: &mut App| window.draw(cx).clear(cx);
    let Some(path) = cx.update(|cx| workspace.read(cx).doc.as_ref().map(|d| d.path.clone())) else {
        eprintln!("markie-doc-bench no document");
        return;
    };
    let len = |cx: &mut AsyncApp| cx.update(|cx| workspace.read(cx).editor.read(cx).text().len());
    let key = |c: &'static str| Keystroke::parse(c).expect("keystroke");
    // Open again, now that the app is up: open_path to the first frame
    // showing the document, then one keystroke typed at the start of it to
    // the frame that shows it (the document is editable).
    let (open_ms, editable_ms, mode) = cx
        .update_window(handle, |_, window, cx| {
            let t = Instant::now();
            workspace.update(cx, |ws, cx| ws.open_path(&path, window, cx));
            frame(window, cx);
            let open = ms(t);
            workspace.update(cx, |ws, cx| {
                ws.editor.update(cx, |s, cx| s.set_selected_range(0..0, cx));
                ws.focus_editor(window, cx);
            });
            window.dispatch_keystroke(key("x"), cx);
            frame(window, cx);
            let mode = format!("{:?} large={}", workspace.read(cx).mode, workspace.read(cx).doc.as_ref().is_some_and(|d| d.large));
            (open, ms(t), mode)
        })
        .unwrap_or_default();
    let starts_x = cx.update(|cx| workspace.read(cx).editor.read(cx).text().slice(0..1).to_string() == "x");
    eprintln!("markie-doc-bench mode {mode} bytes {}", len(cx));
    eprintln!("markie-doc-bench reopen_first_frame_ms {open_ms:.2}");
    eprintln!("markie-doc-bench reopen_editable_ms {editable_ms:.2} typed_landed {starts_x}");
    // In View: ⌘A in the rich editor, from the keystroke to the end of the
    // frame showing it, then 30 frames scrolled with everything selected,
    // after the same 30 with nothing selected. Each frame read the whole
    // selection's marks for the toolbar, about 280 ms at 900 KB in a debug
    // build, until `Editor::toolbar` read them in place.
    let select_all = cx
        .update_window(handle, |_, window, cx| {
            if workspace.read(cx).mode != super::Mode::View {
                return None;
            }
            let rich = workspace.read(cx).rich.clone();
            rich.read(cx).focus_handle().clone().focus(window, cx);
            frame(window, cx);
            let scrolled = |window: &mut Window, cx: &mut App| -> Vec<f64> {
                let frames = (1..=30)
                    .map(|i| {
                        let t = Instant::now();
                        rich.update(cx, |r, cx| r.set_scroll_y(i as f32 * 120., cx));
                        frame(window, cx);
                        ms(t)
                    })
                    .collect();
                rich.update(cx, |r, cx| r.set_scroll_y(0., cx));
                frame(window, cx);
                frames
            };
            // The same frames with nothing selected, to compare.
            let plain = scrolled(window, cx);
            let t = Instant::now();
            window.dispatch_keystroke(key("cmd-a"), cx);
            frame(window, cx);
            let select = ms(t);
            let selected = rich.read(cx).editor.has_selection();
            let held = scrolled(window, cx);
            window.dispatch_keystroke(key("left"), cx);
            frame(window, cx);
            Some((select, selected, plain, held))
        })
        .ok()
        .flatten();
    if let Some((select, selected, plain, held)) = select_all {
        eprintln!("markie-doc-bench select_all_ms {select:.2} selected {selected}");
        spread("rich_scroll_frame_ms", &plain);
        spread("select_all_scroll_frame_ms", &held);
    }
    // Typing: 30 characters at the start, then 30 at the end, one frame each.
    let typing = |at_end: bool, cx: &mut AsyncApp| {
        let before = len(cx);
        let samples: Vec<f64> = cx
            .update_window(handle, |_, window, cx| {
                workspace.update(cx, |ws, cx| {
                    let end = if at_end { ws.editor.read(cx).text().len() } else { 0 };
                    ws.editor.update(cx, |s, cx| s.set_selected_range(end..end, cx));
                    ws.focus_editor(window, cx);
                });
                frame(window, cx);
                (0..30)
                    .map(|i| {
                        let t = Instant::now();
                        window.dispatch_keystroke(key(if i % 6 == 5 { "space" } else { "e" }), cx);
                        frame(window, cx);
                        ms(t)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let landed = len(cx) - before;
        (samples, landed)
    };
    let (start, landed) = typing(false, cx);
    spread(&format!("type_start_ms landed {landed}"), &start);
    executor.timer(Duration::from_millis(400)).await;
    let (end, landed) = typing(true, cx);
    spread(&format!("type_end_ms landed {landed}"), &end);
    executor.timer(Duration::from_millis(400)).await;
    // Scroll: to the top, find the bottom, then 600 frames that sweep the
    // whole document top to bottom.
    let center = cx.update_window(handle, |_, window, _| {
        let size = window.viewport_size();
        point(size.width / 2., size.height / 2.)
    }).unwrap_or_default();
    let offset = |cx: &mut AsyncApp| cx.update(|cx| f32::from(workspace.read(cx).editor.read(cx).scroll_offset().y));
    let _ = cx.update_window(handle, |_, window, cx| {
        workspace.update(cx, |ws, cx| ws.editor.update(cx, |s, cx| s.set_scroll_offset(point(px(0.), px(-1.0e9)), cx)));
        frame(window, cx);
        frame(window, cx);
    });
    let bottom = offset(cx);
    let _ = cx.update_window(handle, |_, window, cx| {
        workspace.update(cx, |ws, cx| ws.editor.update(cx, |s, cx| s.set_scroll_offset(point(px(0.), px(0.)), cx)));
        frame(window, cx);
        frame(window, cx);
    });
    let wheel = |dy: f32, phase: TouchPhase| {
        PlatformInput::Scroll(ScrollEvent { position: center, delta: ScrollDelta::Pixels(point(px(0.), px(dy))), modifiers: Modifiers::default(), touch_phase: phase, source: ScrollSource::Pointer })
    };
    // The sweep sets the offset itself: the editor caps how far one wheel
    // event moves, and a sweep of a 100 MB file by wheel would take hours.
    let steps = 600;
    let step = bottom.abs() / steps as f32;
    let mut sweep = Vec::new();
    for i in 0..steps {
        let cost = cx
            .update_window(handle, |_, window, cx| {
                let t = Instant::now();
                let y = -step * (i + 1) as f32;
                workspace.update(cx, |ws, cx| ws.editor.update(cx, |s, cx| s.set_scroll_offset(point(px(0.), px(y)), cx)));
                frame(window, cx);
                ms(t)
            })
            .unwrap_or(0.);
        sweep.push(cost);
        if i % 30 == 29 {
            executor.timer(Duration::from_millis(4)).await;
        }
    }
    eprintln!("markie-doc-bench scroll_height_px {:.0} reached_px {:.0}", bottom.abs(), offset(cx).abs());
    spread("scroll_sweep_frame_ms", &sweep);
    // A trackpad-like flick back near the top: 240 events 40 points apart.
    let _ = cx.update_window(handle, |_, window, cx| {
        workspace.update(cx, |ws, cx| ws.editor.update(cx, |s, cx| s.set_scroll_offset(point(px(0.), px(0.)), cx)));
        frame(window, cx);
    });
    let mut flick = Vec::new();
    for i in 0..240 {
        let cost = cx
            .update_window(handle, |_, window, cx| {
                let t = Instant::now();
                window.dispatch_event(wheel(-40., if i == 0 { TouchPhase::Started } else { TouchPhase::Moved }), cx);
                frame(window, cx);
                ms(t)
            })
            .unwrap_or(0.);
        flick.push(cost);
    }
    spread("scroll_flick_frame_ms", &flick);
    // Save: ⌘S's own function until the save has landed: written, recorded
    // as saved, and a frame drawn after. A large document saves on its own
    // thread, so the main thread is free sooner (`save_main_ms`); `save_ms`
    // is the whole save, as Electron's figure runs to main's write finishing.
    // An autosave still running from the typing above finishes untimed.
    executor.timer(Duration::from_millis(400)).await;
    let _ = cx.update(|cx| workspace.update(cx, |ws, cx| ws.wait_for_save(cx)));
    let t = Instant::now();
    let save_main_ms = cx
        .update_window(handle, |_, window, cx| {
            workspace.update(cx, |ws, cx| ws.save(window, cx));
            frame(window, cx);
            ms(t)
        })
        .unwrap_or(0.);
    while cx.update(|cx| workspace.read(cx).save_in_flight()) {
        executor.timer(Duration::from_millis(1)).await;
    }
    let _ = cx.update_window(handle, |_, window, cx| frame(window, cx));
    let save_ms = ms(t);
    eprintln!("markie-doc-bench save_main_ms {save_main_ms:.2}");
    let on_disk = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    eprintln!("markie-doc-bench save_ms {save_ms:.2} bytes_on_disk {on_disk} dirty_after {}", cx.update(|cx| workspace.read(cx).dirty));
}
