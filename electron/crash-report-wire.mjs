// What a crash or error report looks like when it leaves a Markie app.
//
// Markie's desktop and mobile apps send crash and error reports to Little
// Friend, ZVN's own analytics, as `$error` events in its wire format (the
// contract lives in littlefriend-analytics/packages/contract). Nothing else is
// sent: no page views, no usage, no identity.
//
// This file is the single place that decides what a report contains, so every
// byte that leaves a device is written down here and tested here. It is pure,
// dependency-free ESM: Electron's main process loads it with require(), and the
// mobile app bundles it with Vite. The desktop renderer and the web build never
// import it (src/lib/crash-reports-web.test.ts pins that).
//
// What a report carries:
//   - the error's type (TypeError) and its message, scrubbed;
//   - stack frames as function names and file names inside the app bundle
//     (/assets/index-abc.js, /electron/main.js), never an absolute path;
//   - the app version as the release, the channel as the environment;
//   - the kind of failure, the process it happened in, the OS and the CPU.
// What it never carries: document text, file paths, document titles, account
// ids or emails. The collector scrubs everything again on arrival; this is the
// first of the two passes, not the only one.

/** Where reports go. The site key is public by design: it only admits `$error` events from the allowed apps. */
export const LITTLE_FRIEND = Object.freeze({
  endpoint: "https://in.littlefriend.io/v1/e",
  siteKey: "lf_8KxN3UVkWzJvjoLx7UW5phtv",
});

/** The app ids Little Friend's "Markie Apps" project admits. */
export const APP_IDS = Object.freeze({ desktop: "com.zvn.markie", mobile: "com.zvn.markie.mobile" });

export const REPORT_LIMITS = Object.freeze({
  /** Reports sent per launch, each fingerprint once. A crash loop sends ten, not ten thousand. */
  perLaunch: 10,
  /** Reports kept on disk waiting for a network or the next launch. */
  outbox: 10,
  /** Events in one request. The collector keeps at most ten `$error` events per batch. */
  perBatch: 10,
  maxMessageLength: 200,
  maxNameLength: 64,
  maxFrames: 30,
  maxStackJson: 4096,
  maxFileLength: 320,
  maxFunctionLength: 120,
  /** The collector refuses an event observed more than a day ago; an older one is sent as of now. */
  maxEventAgeMs: 23 * 60 * 60 * 1000,
});

/** The kinds of failure a report can describe. Sent as the `failure` tag. */
export const FAILURES = Object.freeze([
  "main_crash",
  "renderer_gone",
  "child_process_gone",
  "uncaught_exception",
  "unhandled_rejection",
]);

// Every kept tag value must pass Little Friend's error scrubber unchanged, so
// tag values are short lowercase words only.
const TAG_VALUE_RE = /^[a-z][a-z0-9_-]{0,31}$/;
const TAG_KEYS = ["failure", "process", "reason", "app", "os", "arch"];

const NAME_RE = /^[A-Za-z_$][\w$.]{0,63}$/;
const FUNCTION_RE = /^(?:async |new )?[\p{L}_$<][\p{L}\p{N}_$.<>[\]-]*(?: \[as [\p{L}\p{N}_$.<>-]+\])?$/u;
const OTHER_SOURCE = "[other source]";
const OTHER_HOST = "[other host]";

// ── Message scrubbing ──────────────────────────────────────────────────────

const QUOTES = { '"': '"', "'": "'", "`": "`", "“": "”", "‘": "’", "«": "»" };
const WORD_CHAR_RE = /[\p{L}\p{N}_]/u;
const URL_RE = /\b[a-z][a-z0-9+.-]{1,20}:\/\/[^\s"'`<>(){}]*/gi;
// A path's folders may hold spaces ("/Users/kirby/My Docs/"), and so may its
// file name when it ends in an extension ("Q3 salary review.md"). Taking a few
// words of prose along with a path is the cheap mistake; leaving half a
// document name behind is the expensive one.
const SEG = String.raw`[^\\/\n"'\u0060<>(){}|]`;
const NON_SPACE = String.raw`[^\s\\/"'\u0060<>(){}|]`;
// A folder never ends in a space: "one.md to /other" is two paths, not one.
const DIR = String.raw`${SEG}*${NON_SPACE}`;
const LAST = String.raw`(?:${SEG}*?\.[A-Za-z0-9]{1,8}(?=[\s,;:!?)\]]|$)|${NON_SPACE}*)`;
const LEAD = String.raw`(^|[\s([{=,;:])`;
const WINDOWS_PATH_RE = new RegExp(String.raw`${LEAD}([A-Za-z]:[\\/](?:${DIR}[\\/])*${LAST})`, "g");
const UNC_PATH_RE = new RegExp(String.raw`${LEAD}(\\\\(?:${DIR}[\\/])*${LAST})`, "g");
const TILDE_PATH_RE = new RegExp(String.raw`${LEAD}(~[\\/](?:${DIR}[\\/])*${LAST})`, "g");
const POSIX_PATH_RE = new RegExp(String.raw`${LEAD}(\/(?:${DIR}\/)*${LAST})`, "g");
const SENTINEL = String.fromCharCode(0);
const PROTECTED_RE = new RegExp(`${SENTINEL}(\\d+)${SENTINEL}`, "g");
const EMAIL_RE = /[^\s@/[\]]{1,64}@[^\s@/[\]]{1,253}\.\p{L}{2,24}/giu;
const UUID_RE = /\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/gi;
const IPV4_RE = /\b(?:\d{1,3}\.){3}\d{1,3}\b/g;
const HEX_RE = /\b(?=[0-9a-f]*\d)(?=[0-9a-f]*[a-f])[0-9a-f]{12,}\b/gi;
const TOKEN_RE = /\b(?=[A-Za-z0-9_-]*\d)(?=[A-Za-z0-9_-]*[A-Za-z])[A-Za-z0-9_-]{20,}\b/g;
const DIGITS_RE = /\d{5,}/g;
const INVISIBLE_RE = /[­᠎​-‏⁠-⁤﻿]/g;
const CONTROL_RE = /[\u0000-\u001f\u007f]/g;

/** Every quoted span becomes `[string]`. An unclosed quote hides the rest: its end may be personal. */
function maskQuotes(text) {
  let out = "";
  let i = 0;
  while (i < text.length) {
    const ch = text.charAt(i);
    const close = QUOTES[ch];
    if (close && (i === 0 || !WORD_CHAR_RE.test(text.charAt(i - 1)))) {
      out += "[string]";
      const end = text.indexOf(close, i + 1);
      if (end < 0) return out;
      i = end + 1;
    } else {
      out += ch;
      i++;
    }
  }
  return out;
}

function escapeRegExp(text) {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function truncate(text, max) {
  if (text.length <= max) return text;
  let out = text.slice(0, max);
  // Never leave half a placeholder behind.
  const open = out.lastIndexOf("[");
  if (open > out.lastIndexOf("]")) out = out.slice(0, open);
  return out.trimEnd();
}

/**
 * A message with nothing personal left in it.
 *
 * A path is the usual leak: an ENOENT names the document being edited, and in
 * a local-first editor a document's name is the user's data. So a path is
 * kept only when it points inside the app's own bundle (and then only as the
 * bundle-relative file); every other path, its file name included, becomes
 * `[path]`. Quoted text, emails, ids, tokens, addresses and long numbers go
 * too, and the user's short name wherever it still appears as a word.
 *
 * @param {unknown} input
 * @param {{ home?: string, roots?: string[] }} [opts]
 */
export function scrubMessage(input, { home = "", roots = [] } = {}) {
  if (typeof input !== "string" || !input) return "";
  let text = input.slice(0, 4000).normalize("NFKC").replace(INVISIBLE_RE, "").replace(CONTROL_RE, " ");
  text = text.replace(/\s+/g, " ").trim();
  if (!text) return "";
  // A bundle file that survives is set aside behind a NUL sentinel (control
  // characters were removed above, so no input can forge one), so the rules
  // below cannot take it apart again.
  const kept = [];
  const keep = (file) => {
    kept.push(file);
    return `${SENTINEL}${kept.length - 1}${SENTINEL}`;
  };
  // URLs and paths first, while quotes still delimit them, so an app frame
  // quoted in a message keeps its file name and a quoted document path does not.
  text = text.replace(URL_RE, (url) => {
    const file = bundleFile(url, { roots });
    return file && file.startsWith("/") ? keep(file) : "[url]";
  });
  const pathRule = (_m, lead, path) => {
    const tail = /[.,;:!?]+$/.exec(path)?.[0] ?? "";
    const body = path.slice(0, path.length - tail.length);
    const file = bundleFile(body, { roots });
    return `${lead}${file && file.startsWith("/") ? keep(file) : "[path]"}${tail}`;
  };
  text = text
    .replace(WINDOWS_PATH_RE, pathRule)
    .replace(UNC_PATH_RE, pathRule)
    .replace(TILDE_PATH_RE, (_m, lead) => `${lead}[path]`)
    .replace(POSIX_PATH_RE, (m, lead, path) => {
      // A lone segment such as "/" or "/s" is prose, not a path.
      if (!/^\/[^/]+\/./.test(path) && !/\.[A-Za-z0-9]{1,8}$/.test(path)) return m;
      return pathRule(m, lead, path);
    });
  text = maskQuotes(text);
  if (home) {
    const homeSlash = home.replace(/\\/g, "/");
    text = text.split(home).join("[path]").split(homeSlash).join("[path]");
    const user = homeSlash.slice(homeSlash.lastIndexOf("/") + 1);
    // Only as a whole word: a user named "mark" must not turn "markdown" into "[user]down".
    if (user && user.length > 1) {
      text = text.replace(
        new RegExp(`(^|[^A-Za-z0-9_-])${escapeRegExp(user)}(?=$|[^A-Za-z0-9_-])`, "gi"),
        "$1[user]"
      );
    }
  }
  text = text
    .replace(EMAIL_RE, "[email]")
    .replace(UUID_RE, "[id]")
    .replace(IPV4_RE, "[ip]")
    .replace(HEX_RE, "[id]")
    .replace(TOKEN_RE, "[id]")
    .replace(DIGITS_RE, "[number]")
    .replace(PROTECTED_RE, (_m, i) => kept[Number(i)] ?? "");
  return truncate(text, REPORT_LIMITS.maxMessageLength);
}

// ── Stack frames ───────────────────────────────────────────────────────────

const SEGMENT_RE = /^[A-Za-z0-9_.@[\]+-]{1,80}$/;
const LOCAL_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]"]);

/** A bundle path as it is kept: forward slashes, no query, every segment code-shaped. */
function cleanBundlePath(path) {
  const cut = path.search(/[?#]/);
  let p = (cut < 0 ? path : path.slice(0, cut)).replace(/\\/g, "/");
  if (!p.startsWith("/")) p = `/${p}`;
  p = p.replace(/\/{2,}/g, "/");
  if (p.length > REPORT_LIMITS.maxFileLength) return OTHER_SOURCE;
  const segments = p.split("/").slice(1);
  if (segments.length === 0 || segments.some((s) => s !== "" && (!SEGMENT_RE.test(s) || s === ".."))) {
    return OTHER_SOURCE;
  }
  // A home folder can never be inside the bundle; if one shows up the mapping went wrong.
  if (/^\/(?:Users|home|Documents and Settings)\//i.test(p)) return OTHER_SOURCE;
  return p;
}

/**
 * Where a stack frame points, as it is sent: a path inside the app bundle
 * (`/assets/index-abc.js`, `/electron/main.js`), or a placeholder for anything
 * outside it. Null when there is nothing to name.
 *
 * - `app://markie/x`, `capacitor://localhost/x`, `https://localhost/x` and a
 *   localhost dev server are the bundle's own URLs: their path is kept.
 * - A file inside `app.asar` keeps the part after it.
 * - A file under one of `roots` (the app's own folder in a dev build) keeps
 *   the part under the root.
 * - Everything else, a user's file above all, is `[other source]`.
 *
 * @param {unknown} raw
 * @param {{ roots?: string[] }} [opts]
 * @returns {string | null}
 */
export function bundleFile(raw, { roots = [] } = {}) {
  if (typeof raw !== "string") return null;
  let s = raw.trim();
  if (!s) return null;
  if (s === "<anonymous>" || s === "native" || s.startsWith("node:") || s.startsWith("internal/")) {
    return OTHER_SOURCE;
  }
  const url = /^([a-z][a-z0-9+.-]*):\/\/([^/?#]*)([^?#]*)/i.exec(s);
  if (url) {
    const scheme = url[1].toLowerCase();
    const host = url[2].toLowerCase().replace(/:\d{1,5}$/, "");
    const path = url[3] || "/";
    if (scheme === "file") {
      s = decodeSafely(path).replace(/^\/([A-Za-z]:)/, "$1");
    } else if (scheme === "app" || scheme === "capacitor" || ((scheme === "http" || scheme === "https") && LOCAL_HOSTS.has(host))) {
      // Vite's dev server serves files outside its root as /@fs/<absolute path>.
      if (path.startsWith("/@fs/")) s = decodeSafely(path.slice(4));
      else return cleanBundlePath(decodeSafely(path));
    } else {
      return OTHER_HOST;
    }
  }
  const fsPath = s.replace(/\\/g, "/");
  const asar = /\/app\.asar(?:\.unpacked)?\//.exec(fsPath);
  if (asar) return cleanBundlePath(fsPath.slice(asar.index + asar[0].length - 1));
  for (const root of roots) {
    if (typeof root !== "string" || !root) continue;
    const r = root.replace(/\\/g, "/").replace(/\/+$/, "");
    if (fsPath.startsWith(`${r}/`)) return cleanBundlePath(fsPath.slice(r.length));
  }
  return OTHER_SOURCE;
}

function decodeSafely(text) {
  try {
    return decodeURI(text);
  } catch {
    return text;
  }
}

const FRAME_WITH_NAME = /^\s*at\s+(.+?)\s+\((.+?)(?::(\d+))?(?::(\d+))?\)\s*$/;
const FRAME_BARE = /^\s*at\s+(.+?)(?::(\d+))?(?::(\d+))?\s*$/;
// Safari and Firefox: "fn@url:line:col", "@url:line:col" with no function,
// and Safari's "global code@url:line:col" for top-level code.
const FRAME_AT = /^\s*([^@\s]*|global code|eval code|module code)@(\S+?)(?::(\d+))?(?::(\d+))?\s*$/;

function cleanFunction(fn) {
  if (typeof fn !== "string") return null;
  const s = fn.trim();
  if (!s || s.length > REPORT_LIMITS.maxFunctionLength) return null;
  return FUNCTION_RE.test(s) ? s : null;
}

function lineNumber(v) {
  const n = Number(v);
  return Number.isInteger(n) && n >= 0 && n <= 10_000_000 ? n : null;
}

/**
 * A stack string as frames, innermost first: `[function, file, line, column]`
 * each, the shape Little Friend's `stk` prop takes. A frame with neither a
 * function name nor a file is left out.
 *
 * @param {unknown} stack
 * @param {{ roots?: string[] }} [opts]
 * @returns {Array<[string | null, string | null, number | null, number | null]>}
 */
export function parseStack(stack, { roots = [] } = {}) {
  if (typeof stack !== "string" || !stack) return [];
  /** @type {Array<[string | null, string | null, number | null, number | null]>} */
  const frames = [];
  for (const line of stack.split("\n")) {
    if (frames.length >= REPORT_LIMITS.maxFrames) break;
    let fn = null;
    let file = null;
    let ln = null;
    let col = null;
    let m = FRAME_WITH_NAME.exec(line);
    if (m) {
      [fn, file, ln, col] = [m[1], m[2], m[3], m[4]];
    } else if ((m = FRAME_BARE.exec(line))) {
      [file, ln, col] = [m[1], m[2], m[3]];
    } else if ((m = FRAME_AT.exec(line))) {
      [fn, file, ln, col] = [m[1], m[2], m[3], m[4]];
    } else {
      continue;
    }
    const cleanFn = cleanFunction(fn);
    const cleanFile = bundleFile(file, { roots });
    if (!cleanFn && !cleanFile) continue;
    const line_ = cleanFile ? lineNumber(ln) : null;
    frames.push([cleanFn, cleanFile, line_, line_ === null ? null : lineNumber(col)]);
  }
  return frames;
}

/** Frames as JSON, the outermost left out until it fits. Null when there are none. */
export function encodeStack(frames) {
  const tuples = frames.slice(0, REPORT_LIMITS.maxFrames);
  while (tuples.length > 0) {
    const text = JSON.stringify(tuples);
    if (text.length <= REPORT_LIMITS.maxStackJson) return text;
    tuples.pop();
  }
  return null;
}

const isAppFile = (file) => typeof file === "string" && file.startsWith("/") && !file.includes("/node_modules/");

/** "TypeError: boom" → "TypeError". Empty when the first line names no error type. */
export function errorName(name, stack) {
  for (const candidate of [name, String(stack ?? "").split("\n")[0]?.split(":")[0]]) {
    if (typeof candidate !== "string") continue;
    const s = candidate.trim();
    if (s && s.length <= REPORT_LIMITS.maxNameLength && NAME_RE.test(s)) return s;
  }
  return "";
}

// ── Grouping and limits ────────────────────────────────────────────────────

/** cyrb53: a small string hash, the same one Little Friend groups with. */
export function hash(text) {
  let h1 = 0xdeadbeef;
  let h2 = 0x41c6ce57;
  for (let i = 0; i < text.length; i++) {
    const ch = text.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 2654435761);
    h2 = Math.imul(h2 ^ ch, 1597334677);
  }
  h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507) ^ Math.imul(h2 ^ (h2 >>> 13), 3266489909);
  h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507) ^ Math.imul(h1 ^ (h1 >>> 13), 3266489909);
  return (4294967296 * (2097151 & h2) + (h1 >>> 0)).toString(16).padStart(14, "0");
}

/** What makes two reports the same, for the once-per-launch rule: failure, type, message and top file. */
export function fingerprint(event) {
  const p = event?.p ?? {};
  const failure = p.tags?.failure ?? "";
  return hash(`${failure}\n${p.name ?? ""}\n${String(p.msg ?? "").replace(/\d+/g, "0")}\n${p.src ?? ""}`);
}

/**
 * The per-launch rule: each fingerprint once, and at most `perLaunch` reports
 * in all. `admit` answers whether a report may go and counts it if so.
 */
/** @param {{ perLaunch?: number }} [opts] */
export function createReportGate({ perLaunch = REPORT_LIMITS.perLaunch } = {}) {
  const seen = new Set();
  return {
    admit(fp) {
      if (typeof fp !== "string" || seen.has(fp) || seen.size >= perLaunch) return false;
      seen.add(fp);
      return true;
    },
    get count() {
      return seen.size;
    },
  };
}

// ── Events and batches ─────────────────────────────────────────────────────

const ID_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/** A random event id: 22 characters, so a retried report is recognised as the same one. */
export function randomId() {
  const bytes = new Uint8Array(22);
  globalThis.crypto.getRandomValues(bytes);
  let out = "";
  for (const b of bytes) out += ID_ALPHABET[b % ID_ALPHABET.length];
  return out;
}

function cleanTags(raw) {
  const out = {};
  if (!raw || typeof raw !== "object") return out;
  for (const key of TAG_KEYS) {
    const v = raw[key];
    if (typeof v === "string" && TAG_VALUE_RE.test(v)) out[key] = v;
  }
  return out;
}

const RELEASE_RE = /^[0-9A-Za-z][0-9A-Za-z._+-]{0,63}$/;
const ENVIRONMENTS = new Set(["stable", "early", "nightly", "development"]);

/**
 * One report as a Little Friend `$error` event, scrubbed.
 *
 * @param {{
 *   failure: string,
 *   process?: string,
 *   reason?: string,
 *   name?: string,
 *   message?: string,
 *   stack?: string,
 *   at?: number,
 * }} report
 * @param {{
 *   release: string,
 *   environment: string,
 *   app: "desktop" | "mobile",
 *   os: string,
 *   arch?: string,
 *   home?: string,
 *   roots?: string[],
 *   route?: string,
 *   seq?: number,
 *   now?: number,
 * }} context
 */
export function buildErrorEvent(report, context) {
  const roots = context.roots ?? [];
  const frames = parseStack(report.stack, { roots });
  const top = frames.find((f) => isAppFile(f[1])) ?? frames.find((f) => f[1]) ?? null;
  const name = errorName(report.name, report.stack);
  let msg = scrubMessage(report.message, { home: context.home, roots });
  if (!name && !msg) msg = report.failure ?? "error";
  /** @type {Record<string, any>} */
  const props = {
    kind: report.failure === "unhandled_rejection" ? "rejection" : "error",
    ...(name ? { name } : {}),
    ...(msg ? { msg } : {}),
  };
  if (top?.[1]) {
    props.src = top[1];
    if (top[2] !== null) props.ln = top[2];
    if (top[3] !== null) props.col = top[3];
  }
  const stk = frames.length ? encodeStack(frames) : null;
  if (stk) props.stk = stk;
  if (typeof context.release === "string" && RELEASE_RE.test(context.release)) props.rel = context.release;
  if (ENVIRONMENTS.has(context.environment)) props.env = context.environment;
  props.tags = cleanTags({
    failure: report.failure,
    process: report.process,
    reason: report.reason,
    app: context.app,
    os: context.os,
    arch: context.arch,
  });
  const now = context.now ?? Date.now();
  const at = typeof report.at === "number" && Number.isFinite(report.at) ? report.at : now;
  return {
    i: randomId(),
    n: "$error",
    // The collector refuses an event from more than a day ago. A crash found at
    // the next launch a week later is still worth one report, as of now.
    t: Math.trunc(at > now || now - at > REPORT_LIMITS.maxEventAgeMs ? now : at),
    q: Number.isInteger(context.seq) && context.seq >= 0 ? context.seq : 0,
    u: context.route ?? "/app",
    p: props,
  };
}

/**
 * The request body for a few events. `app` is the app block, or null on
 * Windows and Linux, which Little Friend has no app platform for.
 *
 * @param {object[]} events
 * @param {{ app: { i: string, p: "macos" | "ios" | "android", d: "desktop" | "mobile" | "tablet", v: string } | null, sdk: string, test?: boolean }} opts
 */
export function buildBatch(events, { app, sdk, test = false }) {
  return {
    v: 1,
    k: LITTLE_FRIEND.siteKey,
    m: "a",
    sv: String(sdk).slice(0, 24),
    ...(test ? { d: 1 } : {}),
    ...(app ? { a: app } : {}),
    e: events.slice(0, REPORT_LIMITS.perBatch),
  };
}

/** Whether a response means the events are done with: taken, or refused for good. */
export function settled(status) {
  // 2xx: taken. 4xx other than 408 and 429: a malformed or refused batch that
  // will never be accepted, so retrying it only repeats the refusal.
  return (status >= 200 && status < 300) || (status >= 400 && status < 500 && status !== 408 && status !== 429);
}
