//! Exercise the actual chooser, keyboard routing, in-memory GPUI clipboard
//! and Save As dialog. No window on screen, keychain or system clipboard.
use super::{Mode, Registry, Workspace, first_run, source};
use gpui_kit::{AppContext as _, ClipboardItem, Focusable as _, WindowOptions, point};
use gpui_scene::TestAppContext;

#[gpui_scene::test]
fn paste_into_new_markdown(cx: &mut TestAppContext) {
    // A workspace uses process-wide paths. Give it a private process and
    // profile rather than changing those paths for parallel tests.
    const CHILD: &str = "MARKIE_NEW_MARKDOWN_TEST";
    let Some(profile) = std::env::var_os(CHILD) else {
        let dir = tempfile::tempdir().unwrap();
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "workspace::paste_tests::paste_into_new_markdown", "--nocapture"])
            .env(CHILD, dir.path())
            .env("MARKIE_RS_DATA_DIR", dir.path())
            .env("MARKIE_RS_DOCUMENTS_DIR", dir.path())
            .env("MARKIE_RS_CLOUD_SERVER", "http://127.0.0.1:1")
            .output().unwrap();
        let out = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success() && out.contains("1 passed"), "{out}\n{}", String::from_utf8_lossy(&run.stderr));
        return;
    };
    let dir = std::path::PathBuf::from(profile);
    assert_eq!(markie_core::paths::data_dir(), dir);
    assert_eq!(markie_core::paths::default_root(), dir.join("Markie"));
    // A returning user with no recent files. There is no grid to take focus.
    let reg = Registry::open(&dir.join("registry.db")).unwrap();
    reg.set_setting(first_run::SEEN_KEY, "1").unwrap();
    drop(reg);

    let (window, workspace) = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::bind_keys(cx);
        markie_editor::bind_keys(cx);
        source::bind_keys(cx);
        cx.bind_keys(super::projects_keys());
        super::bind_csv_keys(cx);
        crate::menus::bind_app_actions(cx);
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            let ws = cx.new(|cx| Workspace::new(Vec::new(), window, cx));
            let focus = ws.read(cx).startup_focus(cx);
            window.defer(cx, move |window, cx| focus.focus(window, cx));
            ws
        }).unwrap()
    });
    cx.run_until_parked();

    let text = "> First paragraph.\n>\n> Second paragraph with \"quotes\".\n>\n> Last line.";
    for (mode, expected) in [("cmd-1", Mode::View), ("cmd-2", Mode::Source), ("cmd-3", Mode::Split)] {
        if mode != "cmd-1" {
            cx.simulate_keystrokes(window, mode);
        }
        if expected == Mode::Source {
            // The previous buffer had more than one cursor.
            cx.update(|cx| workspace.update(cx, |ws, _| ws.source_keys.multi = true));
        }
        cx.simulate_keystrokes(window, "cmd-n");
        assert!(cx.read(|cx| workspace.read(cx).dialogs.open.is_open()));
        if cfg!(debug_assertions) && mode == "cmd-3" {
            let mut visual = gpui_scene::VisualTestContext::from_window(window, cx);
            let card = visual.debug_bounds("new-md").unwrap();
            visual.simulate_click(card.center(), Default::default());
            visual.run_until_parked();
        } else {
            cx.simulate_keystrokes(window, "enter");
        }
        window.update(cx, |_, w, cx| {
            let ws = workspace.read(cx);
            assert!(ws.is_untitled() && !ws.dialogs.open.is_open());
            assert_eq!(ws.mode, expected);
            assert!(!ws.source_keys.multi);
            if expected == Mode::Source {
                assert!(ws.editor.read(cx).focus_handle(cx).is_focused(w));
            } else {
                assert!(ws.rich.read(cx).focus_handle().is_focused(w));
            }
        }).unwrap();
        let contents = |cx: &TestAppContext| cx.read(|cx| workspace.read(cx).current_text(cx));
        cx.simulate_keystrokes(window, "t y p e");
        assert_eq!(contents(cx), "type", "{mode}: type without a click before paste");
        cx.simulate_keystrokes(window, "cmd-a backspace");
        assert_eq!(contents(cx), "", "{mode}: clear typed text");
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        cx.simulate_keystrokes(window, "cmd-v");
        assert_eq!(contents(cx), text, "{mode}: paste without a click");
        cx.simulate_keystrokes(window, "cmd-z");
        assert_eq!(contents(cx), "", "{mode}: undo");
        if expected == Mode::View {
            let mut visual = gpui_scene::VisualTestContext::from_window(window, cx);
            let size = visual.update(|w, _| w.viewport_size());
            visual.simulate_click(point(size.width * 0.5, size.height * 0.5), Default::default());
            visual.simulate_keystrokes("cmd-v");
            assert_eq!(contents(cx), text, "paste after clicking the empty page");
            visual.simulate_keystrokes("cmd-z");
        }
        cx.dispatch_action(window, source::EditPaste);
        assert_eq!(contents(cx), text, "{mode}: Edit > Paste");

        let file = dir.join(format!("{mode}.md"));
        cx.simulate_keystrokes(window, "cmd-s");
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| Some(file.clone()));
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(file).unwrap(), text);
        assert_eq!(contents(cx), text, "{mode}: reopened");

        cx.simulate_keystrokes(window, "cmd-a");
        cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
        cx.simulate_keystrokes(window, "cmd-v");
        assert_eq!(contents(cx), text, "{mode}: empty paste keeps the selection");
        // Source's programmatic replace API can edit read-only text.
        // The user-facing paste command must still respect the lock.
        if expected == Mode::Source {
            let lock = |cx: &mut TestAppContext, locked: bool| cx.update(|cx| {
                workspace.update(cx, |ws, cx| {
                    ws.collab.role = locked.then_some(markie_cloud::sharing::view::ShareRoleState::Viewer);
                    cx.notify();
                });
            });
            lock(cx, true);
            assert!(!cx.read(|cx| workspace.read(cx).editor.read(cx).is_editable()), "view must keep Source locked");
            cx.simulate_keystrokes(window, "x");
            assert_eq!(contents(cx), text, "typing must respect the viewer lock");
            cx.write_to_clipboard(ClipboardItem::new_string("should not replace".into()));
            cx.simulate_keystrokes(window, "cmd-v");
            assert_eq!(contents(cx), text);
            lock(cx, false);
        }
    }

    // A Finder launch also applies startup_focus after opening the file.
    // The workspace must not take the caret back from the plain editor.
    let file = dir.join("blank.txt");
    std::fs::write(&file, "").unwrap();
    window.update(cx, |_, w, cx| {
        workspace.update(cx, |ws, cx| ws.open_path(&file, w, cx));
        workspace.read(cx).startup_focus(cx).focus(w, cx);
    }).unwrap();
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "t y p e");
    assert_eq!(cx.read(|cx| workspace.read(cx).current_text(cx)), "type");
}
