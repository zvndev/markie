//! Crash and error reports to Little Friend, ZVN's own analytics.
//!
//! On by default, and off when the user turns off "Send crash and error
//! reports" in Settings › Advanced. The choice is an explicit opt-out:
//! `crash-reports.json` in the data folder reads `{"disabled": true}` when it
//! is off, and anything else (no file, a file that cannot be read) is on.
//!
//! What leaves the Mac, as one `$error` event per report
//! (littlefriend-analytics `packages/contract/src/errors.ts` and
//! `browser-errors.ts`):
//!
//! - `name`, the error's type: `Panic`, `UncleanExit`, or the logged error's kind.
//! - `msg`, the message after [`scrub_message`]: quoted text, paths, file
//!   names, URLs' paths, the user's name, emails, numbers and ids are gone.
//! - `src`, `ln`, `col` and `stk`: function paths and source file names in
//!   Markie's and its libraries' code, after [`clean_function`] and
//!   [`clean_file`]. Never a folder on this Mac.
//! - `rel`, the app version, and `env`, the channel: `stable`, `early`,
//!   `super-nightly`, or `dev` for a build from source.
//!
//! Never document text, file paths, document titles, account ids or emails.
//! The collector scrubs everything again.
//!
//! How reports travel:
//!
//! - A panic is written to `crash-reports/<id>.json` by the panic hook, with
//!   no network call there. A background thread sends it a moment later if the
//!   process survives the panic, and the next launch sends whatever is left.
//! - `running.json` is written at launch and removed at a clean quit. A launch
//!   that finds it sends one `UncleanExit` for the run that left it, unless that
//!   run already left a panic report.
//! - Errors the app logs with `logs::log_crash` go the same way as panics.
//!
//! Each fingerprint goes once per launch, at most [`MAX_PER_LAUNCH`] reports
//! go per launch, and nothing here ever blocks the app or fails loudly.
//! Little Friend receives reports only from the Mac app (`p: "macos"`), so
//! other platforms never send. The iPad build (rust/ipad) reports too, as
//! `p: "ios"`, and its native crashes and hangs come from MetricKit
//! ([`metrickit_reports`]); it is a dev build, so its reports are test traffic.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const ENDPOINT: &str = "https://in.littlefriend.io/v1/e";
/// The Markie Apps project's public site key. Not a secret.
pub const SITE_KEY: &str = "lf_8KxN3UVkWzJvjoLx7UW5phtv";
/// The bundle id the project allows. Every Rust build reports as the Mac app;
/// the dev build marks its reports as test traffic instead.
pub const APP_ID: &str = "com.zvn.markie";
/// `sv`: at most 24 characters reach the collector.
pub const SDK: &str = concat!("markie-rs-", env!("CARGO_PKG_VERSION"));
/// The app block's platform and device kind.
#[cfg(not(target_os = "ios"))]
const PLATFORM: (&str, &str) = ("macos", "desktop");
#[cfg(target_os = "ios")]
const PLATFORM: (&str, &str) = ("ios", "tablet");
pub const PREFS_FILE: &str = "crash-reports.json";
/// MetricKit payloads already turned into reports, by digest (iPad only).
#[cfg(any(target_os = "ios", test))]
pub const METRICKIT_SEEN_FILE: &str = "metrickit-seen.json";
pub const PENDING_DIR: &str = "crash-reports";
pub const MARKER_FILE: &str = "running.json";
/// Reports sent per launch, and reports kept waiting on disk.
pub const MAX_PER_LAUNCH: usize = 10;
const MAX_PENDING_FILES: usize = 20;
/// A report older than this is dropped instead of sent.
const MAX_PENDING_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// The collector refuses an event observed more than 24 hours ago, so an
/// older report goes with the time it is sent.
const MAX_EVENT_AGE_MS: i64 = 23 * 60 * 60 * 1000;
const MAX_MESSAGE: usize = 200;
const MAX_FRAMES: usize = 30;
const MAX_STACK_JSON: usize = 4096;
const MAX_FUNCTION: usize = 120;
/// The collector's body limit is 16 KiB.
const MAX_BODY: usize = 15 * 1024;
pub const SETTING_LABEL: &str = "Send crash and error reports";
pub const SETTING_DETAIL: &str = "On by default. When Markie crashes or hits an error, it sends the type of error, its message with names, paths and numbers taken out, where in Markie\u{2019}s code it happened, the app version and the update channel. It never sends your documents, their text, titles or file paths, or your account or email. Reports go to Little Friend, ZVN\u{2019}s own analytics.";

// ── The choice ──

pub fn prefs_path(dir: &Path) -> PathBuf {
    dir.join(PREFS_FILE)
}

/// Off only when the file says exactly `"disabled": true`.
pub fn parse_disabled(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .ok()
        .is_some_and(|v| v.get("disabled") == Some(&Value::Bool(true)))
}

pub fn read_enabled(dir: &Path) -> bool {
    !std::fs::read_to_string(prefs_path(dir)).is_ok_and(|t| parse_disabled(&t))
}

/// Answers whether the choice stuck. Turning reports off also drops the
/// reports still waiting to go.
pub fn write_enabled(dir: &Path, enabled: bool) -> bool {
    let _ = std::fs::create_dir_all(dir);
    let ok = std::fs::write(
        prefs_path(dir),
        format!("{{\n  \"disabled\": {}\n}}\n", !enabled),
    )
    .is_ok();
    if !enabled {
        let _ = std::fs::remove_dir_all(dir.join(PENDING_DIR));
    }
    ok
}

/// 0 not read yet, 1 on, 2 off.
static CHOICE: AtomicU8 = AtomicU8::new(0);

fn data_dir() -> PathBuf {
    markie_core::paths::data_dir()
}

/// Whether reports go from this process. `MARKIE_RS_REPORTS=0` turns them off
/// for a scripted run.
pub fn enabled() -> bool {
    if !cfg!(any(target_os = "macos", target_os = "ios")) || std::env::var("MARKIE_RS_REPORTS").is_ok_and(|v| v == "0") {
        return false;
    }
    match CHOICE.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let on = read_enabled(&data_dir());
            CHOICE.store(if on { 1 } else { 2 }, Ordering::Relaxed);
            on
        }
    }
}

/// The Settings switch. Takes effect at once, for this process too.
pub fn set_enabled(on: bool) -> bool {
    CHOICE.store(if on { 1 } else { 2 }, Ordering::Relaxed);
    write_enabled(&data_dir(), on)
}

// ── What a report holds ──

/// One stack frame, already cleaned: `[function, file, line, column]` on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    #[serde(rename = "fn")]
    pub function: Option<String>,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub col: Option<u32>,
}

/// A report as it waits on disk. Everything in it is already scrubbed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// The event id, kept across retries so the collector counts it once.
    pub id: String,
    /// When it happened, epoch ms.
    pub at: i64,
    pub name: String,
    pub msg: String,
    pub src: Option<String>,
    pub ln: Option<u32>,
    pub col: Option<u32>,
    pub frames: Vec<Frame>,
    pub release: String,
    pub environment: String,
    /// Caught and logged, not a crash.
    pub handled: bool,
    /// `panic`, `unclean_exit` or `logged`.
    pub source: String,
    /// Test traffic: never in Little Friend's reports.
    pub test: bool,
    /// The launch that made it, to tell a panic's run from an unclean exit.
    /// Stays on the Mac.
    pub launch: String,
}

/// This launch: who the user is (only to take them out), and what the build is.
#[derive(Debug, Clone)]
pub struct Context {
    pub home: String,
    pub release: String,
    pub environment: String,
    pub test: bool,
    pub launch: String,
}

impl Context {
    pub fn current() -> Self {
        let early = || crate::updates::early_access::read(&data_dir());
        Self {
            home: markie_core::paths::home_dir()
                .to_string_lossy()
                .into_owned(),
            release: markie_core::paths::APP_VERSION.to_string(),
            environment: environment(markie_core::paths::CHANNEL, early).to_string(),
            // The dev build, and any run on a scratch data folder (scripted
            // smoke runs), report as test traffic.
            test: !markie_core::paths::MAC_APP || std::env::var_os("MARKIE_RS_DATA_DIR").is_some(),
            launch: launch_id().to_string(),
        }
    }
}

/// The channel as Little Friend's `env`.
pub fn environment(channel: &str, early_access: impl FnOnce() -> bool) -> &'static str {
    match channel {
        "stable" if early_access() => "early",
        "stable" => "stable",
        "super-nightly" => "super-nightly",
        _ => "dev",
    }
}

fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn launch_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| random_hex(8))
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static regex"))
}

// ── Scrubbing ──

/// A message with nothing personal left in it, at most 200 characters.
/// Stricter than the collector's own scrub, which runs again on arrival.
pub fn scrub_message(text: &str, home: &str) -> String {
    static URL: OnceLock<Regex> = OnceLock::new();
    static WIN_PATH: OnceLock<Regex> = OnceLock::new();
    static PATH: OnceLock<Regex> = OnceLock::new();
    static EMAIL: OnceLock<Regex> = OnceLock::new();
    static UUID: OnceLock<Regex> = OnceLock::new();
    static IP: OnceLock<Regex> = OnceLock::new();
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    static FILE: OnceLock<Regex> = OnceLock::new();
    static DIGITS: OnceLock<Regex> = OnceLock::new();
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = mask_quotes(&flat);
    // The home folder and the user's name, wherever they are.
    if !home.is_empty() && home != "/" {
        out = out.replace(home, "~");
        let user = home.rsplit('/').next().unwrap_or("");
        if user.len() > 1 {
            out = replace_whole_word(&out, user, "[user]");
        }
    }
    // A URL keeps its scheme and host; its path and query can name a document.
    // The kept part waits behind a token, so the rules below leave it alone.
    let mut kept_urls: Vec<String> = Vec::new();
    out = re(
        &URL,
        r"\b([a-zA-Z][a-zA-Z0-9+.-]{1,20})://([^\s/?#]*)[^\s]*",
    )
    .replace_all(&out, |c: &regex::Captures| {
        let host = c[2].rsplit('@').next().unwrap_or("");
        let clean_host = !host.is_empty()
            && host
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | ':'));
        if c[1].eq_ignore_ascii_case("file") || !clean_host {
            return "[path]".to_string();
        }
        kept_urls.push(format!("{}://{host}", c[1].to_ascii_lowercase()));
        format!("\u{0}{}\u{0}", kept_urls.len() - 1)
    })
    .into_owned();
    out = re(&WIN_PATH, r"\b[A-Za-z]:\\[^\s]*")
        .replace_all(&out, "[path]")
        .into_owned();
    out = re(&PATH, r"(^|[\s(\[{,;=:])~?/[^\s()\[\]{},;]*")
        .replace_all(&out, "${1}[path]")
        .into_owned();
    out = re(&EMAIL, r"[^\s@]+@[^\s@]+\.[A-Za-z]{2,}")
        .replace_all(&out, "[email]")
        .into_owned();
    out = re(
        &UUID,
        r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b",
    )
    .replace_all(&out, "[id]")
    .into_owned();
    out = re(&IP, r"\b(?:\d{1,3}\.){3}\d{1,3}\b")
        .replace_all(&out, "[ip]")
        .into_owned();
    // Ids and tokens: a long run of letters and digits with a digit in it.
    out = re(&TOKEN, r"\b[A-Za-z0-9_-]*[0-9][A-Za-z0-9_-]*\b")
        .replace_all(&out, |c: &regex::Captures| {
            let m = &c[0];
            if m.len() >= 12 && m.chars().any(|ch| ch.is_ascii_alphabetic()) {
                "[id]".to_string()
            } else {
                m.to_string()
            }
        })
        .into_owned();
    // A bare file name is a document's title.
    out = re(&FILE, r"[^\s\[\]()]+\.[A-Za-z][A-Za-z0-9]{0,7}\b")
        .replace_all(&out, |c: &regex::Captures| {
            let m = &c[0];
            let ext = m.rsplit('.').next().unwrap_or("");
            // Rust's own sources and dotted code paths (`self.doc`) stay.
            if ext == "rs" || !m.contains(['/', '\\']) && !is_document_ext(ext) {
                m.to_string()
            } else {
                "[file]".to_string()
            }
        })
        .into_owned();
    out = re(&DIGITS, r"\d{5,}")
        .replace_all(&out, "[number]")
        .into_owned();
    for (i, url) in kept_urls.iter().enumerate() {
        out = out.replace(&format!("\u{0}{i}\u{0}"), url);
    }
    truncate(&out.replace('\u{0}', ""), MAX_MESSAGE)
}

fn is_document_ext(ext: &str) -> bool {
    const DOCS: &[&str] = &[
        "md", "markdown", "mdown", "mkd", "mdx", "txt", "text", "rtf", "doc", "docx", "odt",
        "pages", "pdf", "csv", "tsv", "xls", "xlsx", "numbers", "ppt", "pptx", "key", "html",
        "htm", "json", "yaml", "yml", "toml", "xml", "darkmown", "png", "jpg", "jpeg", "gif",
        "heic", "webp", "svg", "zip",
    ];
    DOCS.contains(&ext.to_ascii_lowercase().as_str())
}

/// Every quoted span becomes `[string]`. A quote that never closes hides the rest.
fn mask_quotes(text: &str) -> String {
    let close_of = |c: char| match c {
        '"' => Some('"'),
        '\'' => Some('\''),
        '`' => Some('`'),
        '\u{201c}' => Some('\u{201d}'),
        '\u{2018}' => Some('\u{2019}'),
        '\u{ab}' => Some('\u{bb}'),
        _ => None,
    };
    let mut out = String::with_capacity(text.len());
    let mut prev: Option<char> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if let Some(close) =
            close_of(c).filter(|_| prev.is_none_or(|p| !p.is_alphanumeric() && p != '_'))
        {
            out.push_str("[string]");
            let mut closed = false;
            for d in chars.by_ref() {
                if d == close {
                    closed = true;
                    break;
                }
            }
            if !closed {
                return out;
            }
            prev = Some(']');
            continue;
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

fn replace_whole_word(text: &str, word: &str, with: &str) -> String {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if let Some(after) = rest.strip_prefix(word) {
            let before_ok = text[..i].chars().next_back().is_none_or(|c| !is_word(c));
            let after_ok = after.chars().next().is_none_or(|c| !is_word(c));
            if before_ok && after_ok {
                out.push_str(with);
                i += word.len();
                continue;
            }
        }
        let ch = rest.chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8().max(1);
    }
    out
}

/// Cut on a character boundary, never through a placeholder.
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    if let Some(open) = out.rfind('[')
        && out[open..].find(']').is_none()
    {
        out.truncate(open);
    }
    out.trim_end().to_string()
}

/// An error type as Little Friend keeps it: an identifier of at most 64.
/// `deep-link-shared-failed` reads `DeepLinkSharedFailed`.
pub fn error_name(kind: &str) -> String {
    let mut out = String::new();
    for part in kind
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|p| !p.is_empty())
    {
        let mut cs = part.chars();
        if let Some(first) = cs.next() {
            out.push(first.to_ascii_uppercase());
            out.extend(cs);
        }
    }
    if !out.starts_with(|c: char| c.is_ascii_alphabetic()) {
        out.insert_str(0, "Error");
    }
    out.chars().take(64).collect()
}

/// A Rust function path as an identifier path Little Friend keeps:
/// `markie_rs::workspace::Workspace::open::{{closure}}::h0a1b…` reads
/// `markie_rs.workspace.Workspace.open.<closure>`. `<T as Trait>::f` keeps `T.f`,
/// and generic arguments go. None for a frame with no symbol.
pub fn clean_function(raw: &str) -> Option<String> {
    static HASH: OnceLock<Regex> = OnceLock::new();
    let s = raw.trim();
    if s.is_empty() || s == "<unknown>" {
        return None;
    }
    let s = re(&HASH, r"::h[0-9a-f]{16}$")
        .replace(s, "")
        .replace("{{closure}}", "\u{1}");
    // `<A as B>::rest` keeps `A::rest`.
    let s = match s.strip_prefix('<') {
        Some(inner) => {
            let mut depth = 1usize;
            let mut end = None;
            for (i, c) in inner.char_indices() {
                match c {
                    '<' => depth += 1,
                    '>' => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            match end {
                Some(i) => {
                    let head = &inner[..i];
                    let head = head.split(" as ").next().unwrap_or(head);
                    format!("{head}{}", &inner[i + 1..])
                }
                None => inner.to_string(),
            }
        }
        None => s,
    };
    // Generic arguments go.
    let mut plain = String::with_capacity(s.len());
    let mut depth = 0usize;
    for c in s.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    let dotted = plain.replace("::", ".").replace('\u{1}', "<closure>");
    let kept: String = dotted
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | '<' | '>' | '-'))
        .collect();
    let kept = kept.trim_matches('.').to_string();
    let kept = if kept.chars().count() > MAX_FUNCTION {
        // Keep the innermost end, cut at a dot.
        let tail: String = kept
            .chars()
            .rev()
            .take(MAX_FUNCTION)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        tail.split_once('.')
            .map_or(tail.clone(), |(_, rest)| rest.to_string())
    } else {
        kept
    };
    let first = kept.chars().next()?;
    (first.is_alphabetic() || first == '_' || first == '<').then_some(kept)
}

/// A source file as a frame keeps it: the path inside its crate, from the
/// crate's folder, so no folder on the build machine or this Mac goes.
/// `…/rust/crates/markie-app/src/logs.rs` reads `/markie-app/src/logs.rs`,
/// a registry crate `/gpui-kit-0.10.0/src/app.rs`, the standard library
/// `/std/src/panicking.rs`, and anything else only its file name.
pub fn clean_file(raw: &str) -> Option<String> {
    let s = raw.trim().replace('\\', "/");
    if s.is_empty() {
        return None;
    }
    let after = |marker: &str| s.rfind(marker).map(|i| s[i + marker.len()..].to_string());
    let inside = if let Some(rest) = s.strip_prefix("crates/") {
        rest.to_string()
    } else if let Some(rest) = after("/crates/") {
        rest
    } else if let Some(rest) = after("/registry/src/") {
        // index.crates.io-<hash>/<crate>-<version>/…
        rest.split_once('/')
            .map(|(_, r)| r.to_string())
            .unwrap_or(rest)
    } else if let Some(rest) = after("/git/checkouts/") {
        // <repo>-<hash>/<rev>/…
        let mut parts = rest.splitn(3, '/');
        let repo = parts.next().unwrap_or("");
        let _rev = parts.next();
        let repo = repo.rsplit_once('-').map_or(repo, |(name, _)| name);
        format!("{repo}/{}", parts.next().unwrap_or(""))
    } else if let Some(rest) = after("/library/") {
        rest
    } else if let Some(rest) = after("/vendor/") {
        rest
    } else {
        s.rsplit('/').next().unwrap_or("").to_string()
    };
    let inside = inside.trim_start_matches("./").trim_start_matches('/');
    if inside.is_empty()
        || inside
            .split('/')
            .any(|seg| seg == ".." || seg.starts_with('~'))
    {
        return None;
    }
    Some(format!("/{inside}"))
}

/// A source file, line and column.
type Location = (String, u32, u32);

/// Frames from a Rust backtrace (`N: function` then `at file:line:col`),
/// innermost first, cleaned, without the panic machinery above the code
/// that panicked.
pub fn parse_backtrace(text: &str) -> Vec<Frame> {
    static FN: OnceLock<Regex> = OnceLock::new();
    static AT: OnceLock<Regex> = OnceLock::new();
    let fn_re = re(&FN, r"^\s*\d+:\s+(\S.*?)\s*$");
    let at_re = re(&AT, r"^\s*at\s+(.+?):(\d+):(\d+)\s*$");
    let mut raw: Vec<(String, Option<Location>)> = Vec::new();
    for line in text.lines() {
        if let Some(m) = fn_re.captures(line) {
            raw.push((m[1].to_string(), None));
        } else if let Some(m) = at_re.captures(line)
            && let Some(last) = raw.last_mut()
            && last.1.is_none()
        {
            last.1 = Some((
                m[1].to_string(),
                m[2].parse().unwrap_or(0),
                m[3].parse().unwrap_or(0),
            ));
        }
    }
    let machinery = |f: &str| {
        f.starts_with("std::panicking::")
            || f.starts_with("core::panicking::")
            || f.contains("rust_begin_unwind")
            || f.starts_with("core::option::unwrap_failed")
            || f.starts_with("core::option::expect_failed")
            || f.starts_with("core::result::unwrap_failed")
            || f.contains("render_boundary::capture_panic")
    };
    let start = raw
        .iter()
        .take(30)
        .rposition(|(f, _)| machinery(f))
        .map_or(0, |i| i + 1);
    raw.into_iter()
        .skip(start)
        .filter_map(|(f, at)| {
            let function = clean_function(&f);
            let (file, line, col) = match at {
                Some((file, line, col)) => match clean_file(&file) {
                    Some(file) => (Some(file), Some(line), Some(col)),
                    None => (None, None, None),
                },
                None => (None, None, None),
            };
            (function.is_some() || file.is_some()).then_some(Frame {
                function,
                file,
                line,
                col,
            })
        })
        .take(MAX_FRAMES)
        .collect()
}

/// `stk`: the frames as JSON tuples, the outermost left out until it fits.
pub fn encode_stack(frames: &[Frame]) -> Option<String> {
    let mut tuples: Vec<Value> = frames
        .iter()
        .take(MAX_FRAMES)
        .map(|f| json!([f.function, f.file, f.line, f.col]))
        .collect();
    while !tuples.is_empty() {
        let text = Value::Array(tuples.clone()).to_string();
        if text.len() <= MAX_STACK_JSON {
            return Some(text);
        }
        tuples.pop();
    }
    None
}

/// A `file:line:col` location line, as `Location`'s Display writes it.
fn parse_location(text: &str) -> Option<Location> {
    static LOC: OnceLock<Regex> = OnceLock::new();
    let m = re(&LOC, r"^\s*(?:at\s+)?(\S+\.rs):(\d+):(\d+)\s*$").captures(text)?;
    Some((m[1].to_string(), m[2].parse().ok()?, m[3].parse().ok()?))
}

// ── Building reports ──

fn report(
    ctx: &Context,
    name: String,
    msg: String,
    src: Option<(String, u32, u32)>,
    frames: Vec<Frame>,
    handled: bool,
    source: &str,
) -> Report {
    let (src, ln, col) = match src.and_then(|(f, l, c)| clean_file(&f).map(|f| (f, l, c))) {
        Some((f, l, c)) => (Some(f), Some(l), Some(c)),
        // No location of its own: the first frame in Markie's code that has one.
        None => match frames
            .iter()
            .find(|f| f.file.as_deref().is_some_and(|p| p.starts_with("/markie-")))
            .or_else(|| frames.iter().find(|f| f.file.is_some()))
        {
            Some(f) => (f.file.clone(), f.line, f.col),
            None => (None, None, None),
        },
    };
    Report {
        id: random_hex(12),
        at: now_ms(),
        name,
        msg,
        src,
        ln,
        col,
        frames,
        release: ctx.release.clone(),
        environment: ctx.environment.clone(),
        handled,
        source: source.to_string(),
        test: ctx.test,
        launch: ctx.launch.clone(),
    }
}

/// A panic, from the hook's message, location and backtrace.
pub fn panic_report(
    ctx: &Context,
    message: &str,
    location: Option<(&str, u32, u32)>,
    backtrace: &str,
) -> Report {
    let msg = scrub_message(message, &ctx.home);
    let src = location.map(|(f, l, c)| (f.to_string(), l, c));
    report(
        ctx,
        "Panic".into(),
        msg,
        src,
        parse_backtrace(backtrace),
        false,
        "panic",
    )
}

/// An error the app logged: its kind names it, the detail's first line is
/// the message, and a backtrace or location in the detail places it.
pub fn logged_report(ctx: &Context, kind: &str, detail: &str) -> Report {
    let first = detail.lines().next().unwrap_or("");
    let msg = scrub_message(first, &ctx.home);
    let src = detail.lines().skip(1).take(4).find_map(parse_location);
    report(
        ctx,
        error_name(kind),
        msg,
        src,
        parse_backtrace(detail),
        true,
        "logged",
    )
}

/// The run that left `marker` behind ended without a clean quit.
pub fn unclean_exit_report(ctx: &Context, marker: &Marker) -> Report {
    let mut r = report(
        ctx,
        "UncleanExit".into(),
        "Markie ended without a clean shutdown".into(),
        None,
        Vec::new(),
        false,
        "unclean_exit",
    );
    r.release = marker.release.clone();
    r.environment = marker.environment.clone();
    r.test = marker.test;
    r.launch = marker.launch.clone();
    r.at = marker.at.max(0);
    r
}

// ── MetricKit (iPad) ──

#[cfg(any(target_os = "ios", test))]
pub use metrickit::*;

#[cfg(any(target_os = "ios", test))]
mod metrickit {
    use super::*;

    /// One frame of a MetricKit call stack: the binary and the offset into its
    /// text segment. Never a path: MetricKit gives binary names only.
    fn metrickit_frame(frame: &Value) -> Frame {
        let binary = frame.get("binaryName").and_then(Value::as_str).unwrap_or("?");
        let offset = frame.get("offsetIntoBinaryTextSegment").and_then(Value::as_u64).unwrap_or(0);
        let function = truncate(&format!("{binary} +0x{offset:x}"), MAX_FUNCTION);
        Frame { function: Some(function), file: None, line: None, col: None }
    }

    /// The frames of the attributed thread (the crashed or hung one), innermost
    /// first, at most [`MAX_FRAMES`]. MetricKit nests each caller as the only
    /// `subFrames` entry of its callee.
    fn metrickit_frames(tree: Option<&Value>) -> Vec<Frame> {
        let Some(stacks) = tree.and_then(|t| t.get("callStacks")).and_then(Value::as_array) else { return Vec::new() };
        let stack = stacks
            .iter()
            .find(|s| s.get("threadAttributed").and_then(Value::as_bool) == Some(true))
            .or_else(|| stacks.first());
        let mut out = Vec::new();
        let mut next = stack.and_then(|s| s.get("callStackRootFrames")).and_then(Value::as_array).and_then(|f| f.first());
        while let Some(frame) = next {
            if out.len() >= MAX_FRAMES {
                break;
            }
            out.push(metrickit_frame(frame));
            next = frame.get("subFrames").and_then(Value::as_array).and_then(|f| f.first());
        }
        out
    }

    /// Mach exception types MetricKit reports by number.
    fn exception_name(code: i64) -> Option<&'static str> {
        Some(match code {
            1 => "EXC_BAD_ACCESS",
            2 => "EXC_BAD_INSTRUCTION",
            3 => "EXC_ARITHMETIC",
            4 => "EXC_EMULATION",
            5 => "EXC_SOFTWARE",
            6 => "EXC_BREAKPOINT",
            10 => "EXC_CRASH",
            11 => "EXC_RESOURCE",
            12 => "EXC_GUARD",
            _ => return None,
        })
    }

    fn signal_name(signal: i64) -> Option<&'static str> {
        Some(match signal {
            4 => "SIGILL",
            5 => "SIGTRAP",
            6 => "SIGABRT",
            7 => "SIGEMT",
            8 => "SIGFPE",
            9 => "SIGKILL",
            10 => "SIGBUS",
            11 => "SIGSEGV",
            12 => "SIGSYS",
            13 => "SIGPIPE",
            _ => return None,
        })
    }

    /// The reports in one MetricKit diagnostic payload (`MXDiagnosticPayload`'s
    /// `JSONRepresentation`): one `NativeCrash` per crash and one `Hang` per hang.
    /// The message is the exception, signal and termination reason, scrubbed; the
    /// stack is binary names and offsets.
    pub fn metrickit_reports(ctx: &Context, payload: &Value) -> Vec<Report> {
        let at = |d: &Value| d.get("diagnosticMetaData").and_then(|m| m.get("appVersion")).and_then(Value::as_str).map(str::to_string);
        let mut out = Vec::new();
        for crash in payload.get("crashDiagnostics").and_then(Value::as_array).into_iter().flatten() {
            let meta = crash.get("diagnosticMetaData").cloned().unwrap_or(Value::Null);
            let exception = meta.get("exceptionType").and_then(Value::as_i64).and_then(exception_name);
            let signal = meta.get("signal").and_then(Value::as_i64).and_then(signal_name);
            let reason = meta.get("terminationReason").and_then(Value::as_str).map(|r| scrub_message(r, &ctx.home));
            let parts: Vec<String> = [exception.map(str::to_string), signal.map(str::to_string), reason].into_iter().flatten().collect();
            let msg = truncate(&if parts.is_empty() { "Markie crashed".to_string() } else { parts.join(" ") }, MAX_MESSAGE);
            let mut r = report(ctx, "NativeCrash".into(), msg, None, metrickit_frames(crash.get("callStackTree")), false, "metrickit");
            if let Some(v) = at(crash) {
                r.release = v;
            }
            out.push(r);
        }
        for hang in payload.get("hangDiagnostics").and_then(Value::as_array).into_iter().flatten() {
            let duration = hang.get("diagnosticMetaData").and_then(|m| m.get("hangDuration")).and_then(Value::as_str).unwrap_or("");
            // "2.5 sec": whole seconds only, so hangs group together.
            let secs = duration.split_whitespace().next().and_then(|n| n.parse::<f64>().ok()).map(|n| n.round() as u64);
            let msg = match secs {
                Some(n) => format!("Main thread hung for about {n} s"),
                None => "Main thread hung".to_string(),
            };
            let mut r = report(ctx, "Hang".into(), msg, None, metrickit_frames(hang.get("callStackTree")), false, "metrickit");
            if let Some(v) = at(hang) {
                r.release = v;
            }
            out.push(r);
        }
        out
    }

    /// A payload's digest, to remember it was handled.
    fn payload_digest(bytes: &[u8]) -> String {
        format!("{:016x}", bytes.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3)))
    }

    /// Whether `digest` is new, remembering it if so. Keeps the last 64.
    pub fn metrickit_first_time(dir: &Path, digest: &str) -> bool {
        let path = dir.join(METRICKIT_SEEN_FILE);
        let mut seen: Vec<String> = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        if seen.iter().any(|d| d == digest) {
            return false;
        }
        seen.push(digest.to_string());
        let skip = seen.len().saturating_sub(64);
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(&path, serde_json::to_string(&seen[skip..]).unwrap_or_default());
        true
    }

    /// From MetricKit's subscriber (ios/metrics.rs): a payload's JSON, once.
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub fn record_metrickit_json(bytes: &[u8]) {
        let _ = std::panic::catch_unwind(|| {
            let dir = data_dir();
            if !enabled() || !metrickit_first_time(&dir, &payload_digest(bytes)) {
                return;
            }
            let Ok(payload) = serde_json::from_slice::<Value>(bytes) else { return };
            let ctx = Context::current();
            let mut wrote = false;
            for r in metrickit_reports(&ctx, &payload) {
                if admit(&r) && write_pending(&dir, &r) {
                    wrote = true;
                }
            }
            if wrote {
                schedule_send(Duration::from_secs(1));
            }
        });
    }
}

/// What groups a report, the way Little Friend's `errorFingerprint` reads
/// its fields: kind, type, message and file. FNV-1a, for this launch only.
pub fn fingerprint(r: &Report) -> u64 {
    let text = format!(
        "error\n{}\n{}\n{}",
        r.name,
        r.msg,
        r.src.as_deref().unwrap_or("")
    );
    text.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    })
}

/// This launch's sent fingerprints and how many went.
#[derive(Default)]
pub struct Gate {
    seen: HashSet<u64>,
    count: usize,
}

impl Gate {
    /// True the first time a fingerprint comes, while under the cap.
    pub fn admit(&mut self, fp: u64) -> bool {
        if self.count >= MAX_PER_LAUNCH || !self.seen.insert(fp) {
            return false;
        }
        self.count += 1;
        true
    }
}

static GATE: Mutex<Option<Gate>> = Mutex::new(None);

/// `try_lock`: the panic hook may run while this thread holds the lock.
fn admit(r: &Report) -> bool {
    let Ok(mut gate) = GATE.try_lock() else {
        return false;
    };
    gate.get_or_insert_with(Gate::default).admit(fingerprint(r))
}

// ── The wire ──

/// One `$error` event (`WireEvent`). `seq` is its place in the batch.
pub fn wire_event(r: &Report, seq: usize, now: i64) -> Value {
    let t = if now - r.at > MAX_EVENT_AGE_MS || r.at > now + 5 * 60 * 1000 {
        now
    } else {
        r.at
    };
    let mut p = json!({"kind": "error", "name": r.name, "rel": r.release, "env": r.environment, "tags": {"source": r.source}});
    if !r.msg.is_empty() {
        p["msg"] = json!(r.msg);
    }
    if let Some(src) = &r.src {
        p["src"] = json!(src);
        if let Some(ln) = r.ln {
            p["ln"] = json!(ln);
            if let Some(col) = r.col {
                p["col"] = json!(col);
            }
        }
    }
    if let Some(stk) = encode_stack(&r.frames) {
        p["stk"] = json!(stk);
    }
    if r.handled {
        p["handled"] = json!(true);
    }
    json!({"i": r.id, "n": "$error", "t": t, "q": seq, "u": "/", "p": p})
}

/// A `WireBatch` of `$error` events, in aggregate mode, with the app block.
/// No page views and no identity.
pub fn wire_batch(events: Vec<Value>, release: &str, test: bool) -> Value {
    let mut b = json!({
        "v": 1,
        "k": SITE_KEY,
        "m": "a",
        "sv": SDK,
        "a": {"i": APP_ID, "p": PLATFORM.0, "d": PLATFORM.1, "v": release},
        "e": events,
    });
    if test {
        b["d"] = json!(1);
    }
    b
}

/// The request bodies for a set of reports: one batch per release and test
/// flag, each under the collector's size and error limits.
pub fn bodies(reports: &[Report], now: i64) -> Vec<(Vec<String>, String)> {
    let mut groups: Vec<((String, bool), Vec<&Report>)> = Vec::new();
    for r in reports {
        let key = (r.release.clone(), r.test);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(r),
            None => groups.push((key, vec![r])),
        }
    }
    let mut out = Vec::new();
    for ((release, test), list) in groups {
        let mut ids: Vec<String> = Vec::new();
        let mut events: Vec<Value> = Vec::new();
        for r in list {
            let event = wire_event(r, events.len(), now);
            let mut trial = events.clone();
            trial.push(event.clone());
            let too_big = wire_batch(trial, &release, test).to_string().len() > MAX_BODY;
            if !events.is_empty() && (too_big || events.len() >= MAX_PER_LAUNCH) {
                out.push((
                    std::mem::take(&mut ids),
                    wire_batch(std::mem::take(&mut events), &release, test).to_string(),
                ));
            }
            let event = wire_event(r, events.len(), now);
            ids.push(r.id.clone());
            events.push(event);
        }
        if !events.is_empty() {
            out.push((ids, wire_batch(events, &release, test).to_string()));
        }
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Taken (202), or refused for good (400, 403, 413): either way, done.
    Done,
    /// Busy, rate limited or unreachable: try again on a later launch.
    Later,
}

fn post(body: String) -> Outcome {
    let Ok(client) = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .user_agent(SDK)
        .build()
    else {
        return Outcome::Later;
    };
    // No Origin header: the collector refuses an app block that has one.
    match client
        .post(ENDPOINT)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
    {
        Ok(resp) => {
            let status = resp.status().as_u16();
            if status == 429 || status >= 500 {
                Outcome::Later
            } else {
                Outcome::Done
            }
        }
        Err(_) => Outcome::Later,
    }
}

// ── The folder of waiting reports ──

pub fn pending_dir(dir: &Path) -> PathBuf {
    dir.join(PENDING_DIR)
}

/// Write a report to wait for sending. Never panics.
pub fn write_pending(dir: &Path, r: &Report) -> bool {
    let folder = pending_dir(dir);
    let _ = std::fs::create_dir_all(&folder);
    let Ok(text) = serde_json::to_string(r) else {
        return false;
    };
    let tmp = folder.join(format!("{}.tmp", r.id));
    std::fs::write(&tmp, text).is_ok()
        && std::fs::rename(&tmp, folder.join(format!("{}.json", r.id))).is_ok()
}

/// The reports waiting, oldest first. Files that cannot be read, are too
/// old, repeat a fingerprint or pass the cap are removed.
pub fn read_pending(dir: &Path, now: i64) -> Vec<Report> {
    let folder = pending_dir(dir);
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return Vec::new();
    };
    let mut found: Vec<(PathBuf, Option<Report>)> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            let r = std::fs::read_to_string(&p)
                .ok()
                .and_then(|t| serde_json::from_str::<Report>(&t).ok());
            (p, r)
        })
        .collect();
    found.sort_by_key(|(_, r)| r.as_ref().map_or(i64::MIN, |r| r.at));
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    for (path, r) in found {
        match r {
            Some(r)
                if now - r.at <= MAX_PENDING_AGE_MS
                    && kept.len() < MAX_PENDING_FILES
                    && seen.insert(fingerprint(&r)) =>
            {
                kept.push(r)
            }
            _ => {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    kept
}

pub fn remove_pending(dir: &Path, id: &str) {
    let _ = std::fs::remove_file(pending_dir(dir).join(format!("{id}.json")));
}

/// Send what waits, at most [`MAX_PER_LAUNCH`] at a time. With reports off,
/// what waits is dropped instead.
fn send_pending_with(dir: &Path, send: impl Fn(String) -> Outcome) {
    static SENDING: Mutex<()> = Mutex::new(());
    let Ok(_one_at_a_time) = SENDING.lock() else {
        return;
    };
    if !enabled() {
        let _ = std::fs::remove_dir_all(pending_dir(dir));
        return;
    }
    let now = now_ms();
    let mut waiting = read_pending(dir, now);
    waiting.truncate(MAX_PER_LAUNCH);
    for (ids, body) in bodies(&waiting, now) {
        if send(body) == Outcome::Done {
            for id in ids {
                remove_pending(dir, &id);
            }
        }
    }
}

/// One background thread sends, a moment after it is asked, so a burst of
/// reports goes in one request.
fn schedule_send(delay: Duration) {
    static WORKER: OnceLock<Mutex<mpsc::Sender<Duration>>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Duration>();
        let _ = std::thread::Builder::new()
            .name("markie-reports".into())
            .spawn(move || {
                while let Ok(delay) = rx.recv() {
                    std::thread::sleep(delay);
                    while rx.try_recv().is_ok() {}
                    let _ = std::panic::catch_unwind(|| send_pending_with(&data_dir(), post));
                }
            });
        Mutex::new(tx)
    });
    if let Ok(tx) = worker.try_lock() {
        let _ = tx.send(delay);
    }
}

// ── The clean-exit marker ──

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub launch: String,
    pub release: String,
    pub environment: String,
    pub test: bool,
    pub at: i64,
}

pub fn marker_path(dir: &Path) -> PathBuf {
    dir.join(MARKER_FILE)
}

/// What the previous run left, if it did not quit cleanly, and this run's
/// marker in its place. The unclean exit is written to wait for sending,
/// unless the run already left a panic report.
pub fn begin_run(dir: &Path, ctx: &Context, reporting: bool) -> Option<Report> {
    let previous = std::fs::read_to_string(marker_path(dir))
        .ok()
        .and_then(|t| serde_json::from_str::<Marker>(&t).ok());
    let _ = std::fs::create_dir_all(dir);
    let marker = Marker {
        launch: ctx.launch.clone(),
        release: ctx.release.clone(),
        environment: ctx.environment.clone(),
        test: ctx.test,
        at: now_ms(),
    };
    if let Ok(text) = serde_json::to_string(&marker) {
        let _ = std::fs::write(marker_path(dir), text);
    }
    let previous = previous.filter(|_| reporting)?;
    let panicked = read_pending(dir, now_ms())
        .iter()
        .any(|r| r.launch == previous.launch && r.source == "panic");
    if panicked {
        return None;
    }
    let r = unclean_exit_report(ctx, &previous);
    write_pending(dir, &r).then_some(r)
}

/// A clean quit: the next launch finds no marker.
pub fn mark_clean_exit() {
    let _ = std::fs::remove_file(marker_path(&data_dir()));
}

// ── The app's entry points ──

/// At launch, after the single-instance claim: the unclean exit of the last
/// run, this run's marker, and the waiting reports a few seconds later.
pub fn start() {
    let _ = std::panic::catch_unwind(|| {
        let dir = data_dir();
        let on = enabled();
        begin_run(&dir, &Context::current(), on);
        if on || pending_dir(&dir).exists() {
            schedule_send(Duration::from_secs(5));
        }
    });
}

thread_local! {
    static IN_REPORTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// From the panic hook: write the report, and ask for it to go. No network
/// call on this thread.
pub fn record_panic(message: &str, location: Option<(&str, u32, u32)>, backtrace: &str) {
    record(|ctx| panic_report(ctx, message, location, backtrace));
}

/// From `logs::log_crash`: an error the app caught and logged.
pub fn record_logged(kind: &str, detail: &str) {
    record(|ctx| logged_report(ctx, kind, detail));
}

fn record(build: impl FnOnce(&Context) -> Report) {
    // A panic inside this code must not report itself.
    if IN_REPORTS.try_with(|f| f.replace(true)).unwrap_or(true) {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if !enabled() {
            return;
        }
        let r = build(&Context::current());
        if admit(&r) && write_pending(&data_dir(), &r) {
            schedule_send(Duration::from_secs(1));
        }
    }));
    let _ = IN_REPORTS.try_with(|f| f.set(false));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrickit_crashes_and_hangs_become_scrubbed_reports() {
        let payload = json!({
            "timeStampBegin": "2026-12-13 00:00:00",
            "crashDiagnostics": [{
                "diagnosticMetaData": {"appVersion": "0.10.3", "exceptionType": 1, "signal": 11,
                    "terminationReason": "Namespace SIGNAL, Code 11 at /Users/kirby/Documents/secret.md"},
                "callStackTree": {"callStackPerThread": true, "callStacks": [
                    {"threadAttributed": false, "callStackRootFrames": [{"binaryName": "libsystem_kernel.dylib", "offsetIntoBinaryTextSegment": 1}]},
                    {"threadAttributed": true, "callStackRootFrames": [{"binaryName": "markie-rs", "offsetIntoBinaryTextSegment": 4096,
                        "subFrames": [{"binaryName": "UIKitCore", "offsetIntoBinaryTextSegment": 255}]}]}
                ]}
            }],
            "hangDiagnostics": [{
                "diagnosticMetaData": {"appVersion": "0.10.3", "hangDuration": "2.6 sec"},
                "callStackTree": {"callStacks": [{"threadAttributed": true, "callStackRootFrames": [{"binaryName": "markie-rs", "offsetIntoBinaryTextSegment": 16}]}]}
            }]
        });
        let reports = metrickit_reports(&ctx(), &payload);
        assert_eq!(reports.len(), 2);
        let crash = &reports[0];
        assert_eq!(crash.name, "NativeCrash");
        assert!(crash.msg.starts_with("EXC_BAD_ACCESS SIGSEGV"), "{}", crash.msg);
        assert!(!crash.msg.contains("secret.md") && !crash.msg.contains("kirby"), "{}", crash.msg);
        assert_eq!(crash.frames.iter().map(|f| f.function.clone().unwrap()).collect::<Vec<_>>(), ["markie-rs +0x1000", "UIKitCore +0xff"]);
        assert!(crash.frames.iter().all(|f| f.file.is_none()));
        assert_eq!(crash.source, "metrickit");
        let hang = &reports[1];
        assert_eq!(hang.name, "Hang");
        assert_eq!(hang.msg, "Main thread hung for about 3 s");
        assert_eq!(hang.frames.len(), 1);
        assert!(metrickit_reports(&ctx(), &json!({})).is_empty());
    }

    #[test]
    fn a_metrickit_payload_is_handled_once() {
        let dir = tempfile::tempdir().unwrap();
        assert!(metrickit_first_time(dir.path(), "a"));
        assert!(!metrickit_first_time(dir.path(), "a"));
        assert!(metrickit_first_time(dir.path(), "b"));
    }

    fn ctx() -> Context {
        Context {
            home: "/Users/jane".into(),
            release: "0.10.0".into(),
            environment: "stable".into(),
            test: false,
            launch: "a1b2c3d4".into(),
        }
    }

    const BACKTRACE: &str = "   0: std::backtrace_rs::backtrace::libunwind::trace
             at /rustc/90b35a6239c3d8bdabc530a6a0816f7ff89a0aaf/library/std/src/../../backtrace/src/backtrace/libunwind.rs:116:5
   1: std::backtrace::Backtrace::create
   2: markie_rs::logs::install_panic_hook::{{closure}}
             at ./crates/markie-app/src/logs.rs:429:25
   3: std::panicking::rust_panic_with_hook
   4: __rustc::rust_begin_unwind
   5: core::panicking::panic_fmt
             at /rustc/90b35a6239c3d8bdabc530a6a0816f7ff89a0aaf/library/core/src/panicking.rs:75:14
   6: markie_rs::workspace::Workspace::open_path::{{closure}}
             at /Users/jane/Code/markie/rust/crates/markie-app/src/workspace.rs:812:9
   7: <gpui::app::App as gpui::AppContext>::update::h0123456789abcdef
             at /Users/jane/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-pre-0.3.12/src/app.rs:2200:3
   8: <unknown>
   9: core::ops::function::FnOnce::call_once<fn(), ()>";

    #[test]
    fn scrub_removes_what_names_the_user_or_their_documents() {
        let home = "/Users/jane";
        let cases = [
            (
                "open /Users/jane/Desktop/Q3 salary.md failed",
                "open [path] [file] failed",
            ),
            (
                "could not read \"Board minutes.docx\": denied",
                "could not read [string]: denied",
            ),
            ("mail jane@example.com now", "mail [email] now"),
            ("jane wrote markdown", "[user] wrote markdown"),
            (
                "fetch https://api.markiedocs.com/api/docs/8f2a9c1e44b0 failed",
                "fetch https://api.markiedocs.com failed",
            ),
            ("file:///Users/jane/notes.md", "[path]"),
            ("C:\\Users\\Jane\\notes.md gone", "[path] gone"),
            (
                "id 3f2504e0-4f89-11d3-9a0c-0305e82c3301 and 1234567",
                "id [id] and [number]",
            ),
            ("token abcdef0123456789xyz", "token [id]"),
            ("from 192.168.1.20", "from [ip]"),
            ("saving Plan.md failed", "saving [file] failed"),
            (
                "called `Option::unwrap()` on a `None` value",
                "called [string] on a [string] value",
            ),
            (
                "index out of bounds: the len is 3 but the index is 7",
                "index out of bounds: the len is 3 but the index is 7",
            ),
            (
                "can't borrow self.state twice in workspace.rs",
                "can't borrow self.state twice in workspace.rs",
            ),
            ("unclosed 'quote with secret text", "unclosed [string]"),
        ];
        for (input, want) in cases {
            let got = scrub_message(input, home);
            assert_eq!(got, want, "{input:?}");
            assert!(!got.contains("jane") && !got.contains("Jane"), "{got}");
        }
        // The first case keeps no document name with an extension, the path is gone.
        assert!(!scrub_message("open /Users/jane/Desktop/Q3.md", home).contains("Q3"));
        let long = "x ".repeat(300);
        assert!(scrub_message(&long, home).chars().count() <= 200);
        assert_eq!(truncate("abc [string]", 8), "abc");
    }

    #[test]
    fn functions_and_files_keep_only_code_paths() {
        assert_eq!(
            clean_function("markie_rs::workspace::Workspace::open_path::{{closure}}").as_deref(),
            Some("markie_rs.workspace.Workspace.open_path.<closure>")
        );
        assert_eq!(
            clean_function("<gpui::app::App as gpui::AppContext>::update::h0123456789abcdef")
                .as_deref(),
            Some("gpui.app.App.update")
        );
        assert_eq!(
            clean_function("core::ops::function::FnOnce::call_once<fn(), ()>").as_deref(),
            Some("core.ops.function.FnOnce.call_once")
        );
        assert_eq!(
            clean_function("<alloc::boxed::Box<F,A> as core::ops::function::Fn<Args>>::call")
                .as_deref(),
            Some("alloc.boxed.Box.call")
        );
        assert_eq!(clean_function("<unknown>"), None);
        assert!(clean_function(&"a::".repeat(100)).unwrap().len() <= MAX_FUNCTION);
        assert_eq!(
            clean_file("/Users/jane/Code/markie/rust/crates/markie-app/src/workspace.rs")
                .as_deref(),
            Some("/markie-app/src/workspace.rs")
        );
        assert_eq!(
            clean_file("crates/markie-core/src/save.rs").as_deref(),
            Some("/markie-core/src/save.rs")
        );
        assert_eq!(
            clean_file("./crates/markie-app/src/logs.rs").as_deref(),
            Some("/markie-app/src/logs.rs")
        );
        assert_eq!(
            clean_file("/Users/jane/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-pre-0.3.12/src/app.rs").as_deref(),
            Some("/gpui-pre-0.3.12/src/app.rs")
        );
        assert_eq!(
            clean_file(
                "/rustc/90b35a6239c3d8bdabc530a6a0816f7ff89a0aaf/library/core/src/panicking.rs"
            )
            .as_deref(),
            Some("/core/src/panicking.rs")
        );
        assert_eq!(
            clean_file("/Users/jane/elsewhere/thing.rs").as_deref(),
            Some("/thing.rs")
        );
        assert_eq!(
            clean_file("C:\\Users\\Jane\\markie\\rust\\crates\\markie-app\\src\\main.rs")
                .as_deref(),
            Some("/markie-app/src/main.rs")
        );
        assert_eq!(clean_file(""), None);
    }

    #[test]
    fn backtrace_starts_at_the_code_that_panicked() {
        let frames = parse_backtrace(BACKTRACE);
        assert_eq!(
            frames[0].function.as_deref(),
            Some("markie_rs.workspace.Workspace.open_path.<closure>")
        );
        assert_eq!(
            frames[0].file.as_deref(),
            Some("/markie-app/src/workspace.rs")
        );
        assert_eq!(frames[0].line, Some(812));
        assert_eq!(
            frames[1].file.as_deref(),
            Some("/gpui-pre-0.3.12/src/app.rs")
        );
        // `<unknown>` (a stripped release build) has nothing to keep.
        assert_eq!(frames.len(), 3);
        let text = serde_json::to_string(&frames).unwrap();
        assert!(!text.contains("jane") && !text.contains("/Users"), "{text}");
        // A stripped build's backtrace keeps no frames at all.
        assert!(parse_backtrace("   0: <unknown>\n   1: <unknown>").is_empty());
    }

    #[test]
    fn names_from_logged_kinds() {
        assert_eq!(
            error_name("deep-link-shared-failed"),
            "DeepLinkSharedFailed"
        );
        assert_eq!(error_name("renderer"), "Renderer");
        assert_eq!(error_name("42"), "Error42");
        assert_eq!(error_name(""), "Error");
    }

    #[test]
    fn environments_by_channel() {
        assert_eq!(environment("stable", || false), "stable");
        assert_eq!(environment("stable", || true), "early");
        assert_eq!(environment("super-nightly", || true), "super-nightly");
        assert_eq!(environment("dev", || true), "dev");
    }

    #[test]
    fn consent_is_an_explicit_opt_out() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_enabled(dir.path()), "no file is on");
        std::fs::write(prefs_path(dir.path()), "not json").unwrap();
        assert!(read_enabled(dir.path()), "an unreadable file is on");
        std::fs::write(prefs_path(dir.path()), r#"{"disabled":"yes"}"#).unwrap();
        assert!(read_enabled(dir.path()));
        assert!(write_enabled(dir.path(), false));
        assert!(!read_enabled(dir.path()));
        assert_eq!(
            std::fs::read_to_string(prefs_path(dir.path())).unwrap(),
            "{\n  \"disabled\": true\n}\n"
        );
        assert!(write_enabled(dir.path(), true));
        assert!(read_enabled(dir.path()));
    }

    #[test]
    fn turning_reports_off_drops_what_waits() {
        let dir = tempfile::tempdir().unwrap();
        let r = panic_report(&ctx(), "boom", None, "");
        assert!(write_pending(dir.path(), &r));
        assert_eq!(read_pending(dir.path(), now_ms()).len(), 1);
        write_enabled(dir.path(), false);
        assert!(read_pending(dir.path(), now_ms()).is_empty());
    }

    #[test]
    fn dedupe_and_cap_per_launch() {
        let mut gate = Gate::default();
        let a = panic_report(
            &ctx(),
            "boom",
            Some(("crates/markie-app/src/a.rs", 1, 1)),
            "",
        );
        let again = panic_report(
            &ctx(),
            "boom",
            Some(("crates/markie-app/src/a.rs", 9, 9)),
            "",
        );
        assert_eq!(
            fingerprint(&a),
            fingerprint(&again),
            "the line is not part of the fingerprint"
        );
        assert!(gate.admit(fingerprint(&a)));
        assert!(!gate.admit(fingerprint(&again)));
        for i in 0..20 {
            let r = panic_report(&ctx(), &format!("boom {i}"), None, "");
            let admitted = gate.admit(fingerprint(&r));
            assert_eq!(admitted, i < MAX_PER_LAUNCH - 1, "report {i}");
        }
        // On disk, a repeated fingerprint is dropped too.
        let dir = tempfile::tempdir().unwrap();
        write_pending(dir.path(), &a);
        write_pending(dir.path(), &again);
        assert_eq!(read_pending(dir.path(), now_ms()).len(), 1);
        assert_eq!(
            std::fs::read_dir(pending_dir(dir.path())).unwrap().count(),
            1
        );
    }

    #[test]
    fn old_reports_are_dropped_and_day_old_ones_go_with_now() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = panic_report(&ctx(), "boom", None, "");
        let now = now_ms();
        r.at = now - 8 * 24 * 60 * 60 * 1000;
        write_pending(dir.path(), &r);
        assert!(read_pending(dir.path(), now).is_empty());
        r.at = now - 30 * 60 * 60 * 1000;
        assert_eq!(wire_event(&r, 0, now)["t"], json!(now));
        r.at = now - 1000;
        assert_eq!(wire_event(&r, 0, now)["t"], json!(now - 1000));
    }

    #[test]
    fn unclean_exit_is_reported_once_and_not_after_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let first = Context {
            launch: "launch01".into(),
            release: "0.10.0".into(),
            ..ctx()
        };
        assert!(
            begin_run(dir.path(), &first, true).is_none(),
            "the first run has no marker before it"
        );
        // The first run never quit cleanly.
        let second = Context {
            launch: "launch02".into(),
            release: "0.10.1".into(),
            ..ctx()
        };
        let r = begin_run(dir.path(), &second, true).expect("an unclean exit");
        assert_eq!(r.name, "UncleanExit");
        assert_eq!(r.release, "0.10.0", "the release of the run that ended");
        assert_eq!(read_pending(dir.path(), now_ms()).len(), 1);
        // The second run panicked: its panic is the report, not an unclean exit.
        let mut p = panic_report(&second, "boom", None, "");
        p.launch = "launch02".into();
        write_pending(dir.path(), &p);
        let third = Context {
            launch: "launch03".into(),
            ..ctx()
        };
        assert!(begin_run(dir.path(), &third, true).is_none());
        // A clean quit leaves nothing for the next launch.
        let _ = std::fs::remove_file(marker_path(dir.path()));
        assert!(
            begin_run(
                dir.path(),
                &Context {
                    launch: "launch04".into(),
                    ..ctx()
                },
                true
            )
            .is_none()
        );
        // With reports off, nothing is written.
        let off = tempfile::tempdir().unwrap();
        begin_run(off.path(), &first, false);
        assert!(begin_run(off.path(), &second, false).is_none());
        assert!(!pending_dir(off.path()).exists());
    }

    /// The payload against `packages/contract/src` (events.ts WireBatch,
    /// apps.ts WireApp, errors.ts readErrorFields, browser-errors.ts extras).
    #[test]
    fn payload_matches_the_contract() {
        let mut r = panic_report(
            &ctx(),
            "could not open /Users/jane/Notes/plan.md",
            Some(("crates/markie-app/src/workspace.rs", 812, 9)),
            BACKTRACE,
        );
        r.at = now_ms();
        let logged = logged_report(
            &ctx(),
            "deep-link-shared-failed",
            "status 500 from https://api.markiedocs.com/s/abcDEF123456789xyz",
        );
        let bodies = bodies(&[r.clone(), logged.clone()], now_ms());
        assert_eq!(bodies.len(), 1);
        let (ids, body) = &bodies[0];
        assert_eq!(ids, &vec![r.id.clone(), logged.id.clone()]);
        assert!(body.len() <= 16 * 1024);
        assert!(
            !body.contains("jane") && !body.contains("plan.md") && !body.contains("/Users"),
            "{body}"
        );
        let b: Value = serde_json::from_str(body).unwrap();
        assert_eq!(b["v"], 1);
        assert_eq!(b["k"], SITE_KEY);
        assert!(
            Regex::new(r"^lf_[A-Za-z0-9]{12,40}$")
                .unwrap()
                .is_match(SITE_KEY)
        );
        assert_eq!(b["m"], "a");
        assert!(b.get("s").is_none() && b.get("w").is_none() && b.get("d").is_none());
        assert!(b["sv"].as_str().unwrap().len() <= 24);
        assert_eq!(
            b["a"],
            json!({"i": "com.zvn.markie", "p": "macos", "d": "desktop", "v": "0.10.0"})
        );
        let events = b["e"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        let id_re = Regex::new(r"^[A-Za-z0-9_-]{8,32}$").unwrap();
        let name_re = Regex::new(r"^[A-Za-z_$][\w$.]{0,63}$").unwrap();
        for (i, e) in events.iter().enumerate() {
            assert!(id_re.is_match(e["i"].as_str().unwrap()));
            assert_eq!(e["n"], "$error");
            assert!(e["t"].is_i64());
            assert_eq!(e["q"], i);
            assert_eq!(e["u"], "/");
            let p = &e["p"];
            assert_eq!(p["kind"], "error");
            assert!(name_re.is_match(p["name"].as_str().unwrap()));
            assert!(p["msg"].as_str().unwrap().chars().count() <= 200);
            assert_eq!(p["rel"], "0.10.0");
            assert_eq!(p["env"], "stable");
        }
        let p = &events[0]["p"];
        assert_eq!(p["name"], "Panic");
        assert_eq!(p["msg"], "could not open [path]");
        assert_eq!(p["src"], "/markie-app/src/workspace.rs");
        assert_eq!(p["ln"], 812);
        assert_eq!(p["col"], 9);
        assert_eq!(p["tags"], json!({"source": "panic"}));
        assert!(p.get("handled").is_none());
        let stk: Value = serde_json::from_str(p["stk"].as_str().unwrap()).unwrap();
        assert_eq!(
            stk[0],
            json!([
                "markie_rs.workspace.Workspace.open_path.<closure>",
                "/markie-app/src/workspace.rs",
                812,
                9
            ])
        );
        assert!(p["stk"].as_str().unwrap().len() <= 4096);
        let p = &events[1]["p"];
        assert_eq!(p["name"], "DeepLinkSharedFailed");
        assert_eq!(p["msg"], "status 500 from https://api.markiedocs.com");
        assert_eq!(p["handled"], true);
        assert!(p.get("src").is_none() && p.get("stk").is_none());
        // Test traffic carries the flag; another release goes in its own batch.
        let mut dev = r.clone();
        dev.test = true;
        let mut older = r.clone();
        older.release = "0.9.9".into();
        let split = super::bodies(&[r, dev, older], now_ms());
        assert_eq!(split.len(), 3);
        assert!(
            split
                .iter()
                .any(|(_, b)| serde_json::from_str::<Value>(b).unwrap()["d"] == 1)
        );
        assert!(
            split
                .iter()
                .any(|(_, b)| serde_json::from_str::<Value>(b).unwrap()["a"]["v"] == "0.9.9")
        );
    }

    /// Prints sample bodies for a check against Little Friend's own
    /// `parseWireBatch`: `cargo test -p markie-app reports::tests::sample_bodies
    /// -- --ignored --nocapture`, one body per line after `BODY `.
    #[test]
    #[ignore]
    fn sample_bodies() {
        let marker = Marker {
            launch: "launch01".into(),
            release: "0.10.0".into(),
            environment: "early".into(),
            test: true,
            at: now_ms() - 60_000,
        };
        let mut c = ctx();
        c.test = true;
        let reports = [
            panic_report(
                &c,
                "could not open /Users/jane/Notes/plan.md",
                Some(("crates/markie-app/src/workspace.rs", 812, 9)),
                BACKTRACE,
            ),
            logged_report(
                &c,
                "deep-link-shared-failed",
                "status 500 from https://api.markiedocs.com/s/abcDEF123456789xyz",
            ),
            logged_report(
                &c,
                "renderer",
                &format!(
                    "called `Option::unwrap()` on a `None` value\ncrates/markie-rich/src/layout.rs:40:7\n{BACKTRACE}"
                ),
            ),
            unclean_exit_report(&c, &marker),
        ];
        for (_, body) in bodies(&reports, now_ms()) {
            println!("BODY {body}");
        }
    }

    /// One real report to Little Friend, flagged as test traffic (`d: 1`):
    /// `MARKIE_RS_REPORTS_LIVE=1 cargo test -p markie-app reports::tests::live_send
    /// -- --ignored --nocapture`. Prints the collector's answer, then sends a
    /// second one through the app's own send path.
    #[test]
    #[ignore]
    fn live_send() {
        if std::env::var("MARKIE_RS_REPORTS_LIVE").as_deref() != Ok("1") {
            return;
        }
        let mut c = ctx();
        c.test = true;
        c.environment = "dev".into();
        let r = panic_report(
            &c,
            "live check from a dev build",
            Some(("crates/markie-app/src/reports.rs", 1, 1)),
            BACKTRACE,
        );
        let (_, body) = bodies(std::slice::from_ref(&r), now_ms()).remove(0);
        let resp = reqwest::blocking::Client::new()
            .post(ENDPOINT)
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .unwrap();
        println!(
            "LIVE status {} {}",
            resp.status(),
            resp.text().unwrap_or_default()
        );
        let dir = tempfile::tempdir().unwrap();
        let logged = logged_report(&c, "live-check", "live check through the send path");
        write_pending(dir.path(), &logged);
        send_pending_with(dir.path(), post);
        println!(
            "LIVE send path left {} waiting",
            read_pending(dir.path(), now_ms()).len()
        );
    }

    #[test]
    fn unclean_exit_payload() {
        let marker = Marker {
            launch: "launch01".into(),
            release: "0.10.0-super-nightly.4".into(),
            environment: "super-nightly".into(),
            test: false,
            at: now_ms() - 60_000,
        };
        let r = unclean_exit_report(&ctx(), &marker);
        let e = wire_event(&r, 0, now_ms());
        assert_eq!(e["p"]["name"], "UncleanExit");
        assert_eq!(e["p"]["kind"], "error");
        assert_eq!(e["p"]["rel"], "0.10.0-super-nightly.4");
        assert_eq!(e["p"]["env"], "super-nightly");
        assert_eq!(e["t"], json!(marker.at));
    }

    #[test]
    fn a_large_burst_splits_under_the_body_limit() {
        let many: Vec<Report> = (0..10)
            .map(|i| {
                let mut r = panic_report(&ctx(), &format!("boom {i}"), None, BACKTRACE);
                r.frames = (0..30)
                    .map(|n| Frame {
                        function: Some(format!(
                            "markie_rs.module_with_a_long_name.function_number_{n}"
                        )),
                        file: Some("/markie-app/src/workspace/a_long_file_name.rs".into()),
                        line: Some(n),
                        col: Some(1),
                    })
                    .collect();
                r
            })
            .collect();
        let out = bodies(&many, now_ms());
        assert!(out.len() > 1);
        assert!(out.iter().all(|(_, b)| b.len() <= MAX_BODY));
        assert_eq!(out.iter().map(|(ids, _)| ids.len()).sum::<usize>(), 10);
    }

    #[test]
    fn sending_removes_only_what_was_taken() {
        let dir = tempfile::tempdir().unwrap();
        let r = panic_report(&ctx(), "boom", None, "");
        write_pending(dir.path(), &r);
        // `enabled()` is off on other platforms and under MARKIE_RS_REPORTS=0;
        // the send itself is what this checks.
        if !enabled() {
            return;
        }
        send_pending_with(dir.path(), |_| Outcome::Later);
        assert_eq!(
            read_pending(dir.path(), now_ms()).len(),
            1,
            "kept for a later launch"
        );
        send_pending_with(dir.path(), |body| {
            assert!(body.contains("\"$error\""));
            Outcome::Done
        });
        assert!(read_pending(dir.path(), now_ms()).is_empty());
    }
}
