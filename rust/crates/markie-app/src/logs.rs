//! The crash log. A port of `electron/crash-log.js`.
//!
//! - `markie-crash.log` in Markie RS's own data folder, 1 MB with one
//!   generation of history (`markie-crash.log.1`), one line per entry:
//!   `[<ISO time>] <kind> <detail>`.
//! - Every entry and every panic also becomes a crash or error report for
//!   Little Friend, unless the user turned reports off (`reports.rs`).
//!
//! The panic hook is Rust's stand-in for Electron's `uncaughtException` and
//! `unhandledRejection` handlers: the panic is written to the log and to the
//! reports waiting to go before the default hook runs. It makes no network
//! call.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::Value;

pub const FILE_NAME: &str = "markie-crash.log";
pub const DEFAULT_MAX_BYTES: u64 = 1024 * 1024;

gpui_kit::actions!(markie_logs, [RevealCrashLog, RevealNativeCrashReport]);

/// Finder on macOS, File Explorer on Windows, and neither name is right on Linux.
pub fn reveal_menu_label() -> &'static str {
    if cfg!(target_os = "ios") {
        "Share Crash Log…"
    } else if cfg!(target_os = "macos") {
        "Reveal Crash Log in Finder"
    } else if cfg!(target_os = "windows") {
        "Show Crash Log in Explorer"
    } else {
        "Show Crash Log"
    }
}

// ── The log file ──

pub struct CrashLog {
    pub path: PathBuf,
    pub previous_path: PathBuf,
    max_bytes: u64,
}

impl CrashLog {
    pub fn new(dir: &Path) -> Self {
        Self::with_max(dir, DEFAULT_MAX_BYTES)
    }

    pub fn with_max(dir: &Path, max_bytes: u64) -> Self {
        let path = dir.join(FILE_NAME);
        let previous_path = dir.join(format!("{FILE_NAME}.1"));
        Self { path, previous_path, max_bytes }
    }

    /// Keep one generation. Rotating instead of truncating keeps the entries
    /// that explain a crash loop after the loop writes over the cap.
    fn rotate_if_needed(&self, incoming: u64) {
        let Ok(meta) = std::fs::metadata(&self.path) else { return };
        if meta.len() + incoming <= self.max_bytes {
            return;
        }
        let _ = std::fs::remove_file(&self.previous_path);
        if std::fs::rename(&self.path, &self.previous_path).is_err() {
            let _ = std::fs::write(&self.path, "");
        }
    }

    /// Append one entry. Never panics: this runs on failure paths.
    pub fn log(&self, kind: &str, detail: &str) -> bool {
        let entry = format_entry(&iso_now(), kind, detail);
        self.rotate_if_needed(entry.len() as u64);
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        use std::io::Write as _;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .and_then(|mut f| f.write_all(entry.as_bytes()))
            .is_ok()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn read(&self) -> String {
        std::fs::read_to_string(&self.path).unwrap_or_default()
    }
}

/// `[<time>] <kind> <detail>\n`. An empty detail still leaves the space, as
/// the JavaScript template does.
pub fn format_entry(at: &str, kind: &str, detail: &str) -> String {
    format!("[{at}] {kind} {detail}\n")
}

/// `new Date().toISOString()`: UTC, milliseconds, `Z`.
pub fn iso_now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn data_dir() -> PathBuf {
    markie_core::paths::data_dir()
}

pub fn crash_log() -> CrashLog {
    CrashLog::new(&data_dir())
}

/// `logCrash(kind, detail)`: console, file, then a report unless reports are off.
pub fn log_crash(kind: &str, detail: &str) {
    let _ = std::panic::catch_unwind(|| {
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), "{kind}: {detail}");
    });
    crash_log().log(kind, detail);
    crate::reports::record_logged(kind, detail);
}

/// Log every panic, then let the default hook print it.
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if markie_core::render_boundary::capture_panic(info) {
            return;
        }
        let message = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "panic".to_string()
        };
        let location = info.location().map(|l| format!(" at {}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_default();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let detail = format!("{message}{location}\n{backtrace}");
        crash_log().log("panic", &detail);
        let at = info.location().map(|l| (l.file(), l.line(), l.column()));
        crate::reports::record_panic(&message, at, &backtrace);
        default(info);
    }));
}

// ── Reveal Crash Log ──

/// Help › Reveal Crash Log and, on the Mac, Reveal Native Crash Report,
/// shown over `window`.
pub fn bind_reveal_actions(window: gpui_kit::AnyWindowHandle, cx: &mut gpui_kit::App) {
    on_reveal::<RevealCrashLog>(window, reveal_crash_log, cx);
    #[cfg(target_os = "macos")]
    on_reveal::<RevealNativeCrashReport>(window, reveal_native_crash_report, cx);
}

/// Run `reveal` over `window` when `A` is dispatched. A menu click or a key
/// reaches an app-level action through the active window, and GPUI runs the
/// handler while that window is being updated, so updating it from the
/// handler fails and nothing happens (iPad lane J found it; the Mac did the
/// same). The update waits for the dispatch to end.
fn on_reveal<A: gpui_kit::Action>(window: gpui_kit::AnyWindowHandle, reveal: fn(&mut gpui_kit::Window, &mut gpui_kit::App), cx: &mut gpui_kit::App) {
    cx.on_action(move |_: &A, cx| {
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| reveal(window, cx));
        });
    });
}

/// `revealCrashLog`: an empty-state dialog when nothing was ever logged,
/// otherwise the file selected in Finder.
pub fn reveal_crash_log(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    let log = crash_log();
    if !log.path.exists() {
        let _ = window.prompt(
            gpui_kit::PromptLevel::Info,
            "No crashes have been recorded yet.",
            Some(&format!("If {} does crash, this is where the report will be.", markie_core::paths::APP_NAME)),
            &["OK"],
            cx,
        );
        return;
    }
    reveal_in_file_manager(&log.path);
}

/// Apple records hard native crashes outside the app process on macOS 12+.
/// Reveal its report without copying, changing, or uploading it.
#[cfg(any(target_os = "macos", test))]
fn latest_native_report(dir: &Path) -> Option<PathBuf> {
    use std::io::{BufRead, BufReader, Read as _};

    std::fs::read_dir(dir).ok()?.filter_map(Result::ok).filter_map(|entry| {
        let name = entry.file_name();
        let name = name.to_str()?;
        // macOS names a report for the process: this build's executable, and
        // "markie-rs" for the Mac builds that carried it before.
        let own = format!("{}-", markie_core::paths::BUNDLE_EXECUTABLE);
        if !name.ends_with(".ips") || !(name.starts_with(&own) || name.starts_with("markie-rs-") || name.starts_with("Markie RS-")) {
            return None;
        }
        if !entry.file_type().ok()?.is_file() { return None; }
        let mut header = String::new();
        BufReader::new(std::fs::File::open(entry.path()).ok()?).take(8_192).read_line(&mut header).ok()?;
        let metadata: Value = serde_json::from_str(&header).ok()?;
        let id = metadata.get("bundleID").and_then(Value::as_str);
        let process = metadata.get("name").and_then(Value::as_str);
        if metadata.get("bug_type").and_then(Value::as_str) != Some("309")
            || (id != Some(markie_core::paths::BUNDLE_ID)
                && !(id.is_none() && (process == Some("markie-rs") || process == Some(markie_core::paths::BUNDLE_EXECUTABLE))))
        {
            return None;
        }
        Some((entry.metadata().ok()?.modified().ok()?, entry.path()))
    }).max().map(|(_, path)| path)
}

#[cfg(target_os = "macos")]
pub fn reveal_native_crash_report(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    // A scratch profile must not inspect the machine's real diagnostics.
    let dir = if let Some(dir) = std::env::var_os("MARKIE_RS_DATA_DIR") {
        PathBuf::from(dir).join("DiagnosticReports")
    } else {
        markie_core::paths::home_dir().join("Library/Logs/DiagnosticReports")
    };
    if let Some(path) = latest_native_report(&dir) {
        reveal_in_file_manager(&path);
    } else {
        let _ = window.prompt(
            gpui_kit::PromptLevel::Info, "No native crashes have been recorded yet.", None, &["OK"], cx,
        );
    }
}

#[cfg(test)]
#[test]
fn native_reports_are_discovered_only_for_the_side_app() {
    let scratch = tempfile::tempdir().unwrap();
    let own = scratch.path().join("markie-rs-fixture.ips");
    let file = |bundle: &str, kind| format!("{{\"name\":\"markie-rs\",\"bundleID\":\"{bundle}\",\"bug_type\":\"{kind}\"}}\n{{}}");
    std::fs::write(&own, file("com.zvn.markie.rs", 309)).unwrap();
    std::fs::write(scratch.path().join("markie-rs-electron.ips"), file("com.zvn.markie", 309)).unwrap();
    std::fs::write(scratch.path().join("markie-rs-sample.ips"), file("com.zvn.markie.rs", 288)).unwrap();
    assert_eq!(latest_native_report(scratch.path()), Some(own));
}

pub fn reveal_in_file_manager(path: &Path) {
    // iPad: no Finder; the share sheet offers Save to Files, AirDrop and the rest.
    #[cfg(target_os = "ios")]
    gpui_ios::ios::share_paths(&[path.to_path_buf()]);
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("/usr/bin/open").arg("-R").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_format_matches_electron() {
        assert_eq!(format_entry("2026-11-22T10:00:00.000Z", "panic", "boom"), "[2026-11-22T10:00:00.000Z] panic boom\n");
        assert_eq!(format_entry("t", "kind", ""), "[t] kind \n");
        let now = iso_now();
        assert!(now.ends_with('Z') && now.len() == 24, "{now}");
    }

    #[test]
    fn log_rotates_one_generation() {
        let dir = tempfile::tempdir().unwrap();
        let log = CrashLog::with_max(dir.path(), 60);
        assert!(log.log("first", "a"));
        assert!(log.log("second", "b"));
        assert!(log.log("third", "c"));
        assert!(log.read().contains("third"));
        let previous = std::fs::read_to_string(&log.previous_path).unwrap();
        assert!(previous.contains("second") || previous.contains("first"));
        assert!(!log.read().contains("first"));
    }
}

/// `MARKIE_RS_DEBUG_INPUT=1` prints input diagnostics to stderr with a
/// monotonic timestamp (`watchdog::trace_appkit_input`). Off by default.
pub fn trace_input(message: impl FnOnce() -> String) {
    static ON: OnceLock<bool> = OnceLock::new();
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var("MARKIE_RS_DEBUG_INPUT").is_ok_and(|v| v == "1")) {
        let t = START.get_or_init(std::time::Instant::now).elapsed();
        eprintln!("markie-rs input {:>9.3}s {}", t.as_secs_f64(), message());
    }
}

/// Help › Reveal Crash Log, dispatched through a window as a menu click or
/// a key is, reaches its reveal. Only a stand-in reveal runs: no Finder,
/// no prompt, no window on screen (GPUI's test windows are headless).
#[cfg(test)]
mod reveal_tests {
    use super::{RevealCrashLog, RevealNativeCrashReport, on_reveal};
    use gpui_kit::{App, Context, IntoElement, Render, Window, div};
    use gpui_scene::TestAppContext;
    use std::cell::Cell;

    struct Blank;
    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    thread_local! {
        static REVEALED: Cell<usize> = const { Cell::new(0) };
        static DIRECT_UPDATE_FAILED: Cell<Option<bool>> = const { Cell::new(None) };
    }

    #[gpui_scene::test]
    fn reveal_runs_after_a_window_dispatch(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| Blank);
        let any = window.into();
        cx.update(|cx| {
            on_reveal::<RevealCrashLog>(any, |_, _| REVEALED.with(|r| r.set(r.get() + 1)), cx);
            // What the handler did before: update the window straight away.
            cx.on_action(move |_: &RevealNativeCrashReport, cx: &mut App| {
                let failed = any.update(cx, |_, _, _| ()).is_err();
                DIRECT_UPDATE_FAILED.with(|f| f.set(Some(failed)));
            });
        });
        cx.dispatch_action(any, RevealCrashLog);
        cx.run_until_parked();
        assert_eq!(REVEALED.with(Cell::get), 1, "the reveal ran once, after the dispatch");
        // Why it waits: inside the dispatch the window is lent out, so a
        // direct update fails and the reveal never ran.
        cx.dispatch_action(any, RevealNativeCrashReport);
        assert_eq!(DIRECT_UPDATE_FAILED.with(Cell::get), Some(true), "a direct update inside the dispatch fails");
    }
}
