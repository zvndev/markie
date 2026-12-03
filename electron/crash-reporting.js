// Crash and error reports from the desktop app, sent to Little Friend.
//
// Reports go by default and the user can turn them off in Settings
// ("Send crash and error reports"). The choice is stored as an explicit
// opt-out, so nothing but the user's own "off" stops them, and "off" takes
// effect at once: the waiting reports are deleted and nothing more is sent.
//
// What a report contains is decided in crash-report-wire.mjs, shared with the
// mobile app. This file decides when one is made, keeps it on disk until it is
// sent, and sends it. Every path here fails silently: it runs while the app is
// already broken, and reporting must never become a second failure.
//
// A failure that kills the main process cannot send anything. A JavaScript
// one is written to the outbox before the send is tried, so the next launch
// sends it. A native crash leaves a minidump (Electron's crashReporter keeps
// it on this machine, it is never uploaded) and the session marker it never
// got to clear; the next launch sees both and sends one "main_crash" report,
// which says only that the main process crashed, in which version.

const fsDefault = require("node:fs");
const path = require("node:path");
const wire = require("./crash-report-wire.mjs");

const CONSENT_FILE = "crash-reporting.json";
const OUTBOX_FILE = "crash-reports-pending.json";
const SESSION_FILE = "crash-session.json";
const SEND_TIMEOUT_MS = 15_000;

function consentPath(dir) {
  return path.join(dir, CONSENT_FILE);
}

/**
 * May reports be sent? Yes, unless the user turned them off.
 *
 * A missing file is a user who never touched the switch: yes. A file that is
 * there but unreadable might be an "off" that got damaged, and guessing "on"
 * over a possible "off" is the wrong way round: no.
 *
 * @param {string} dir
 * @param {{ fs?: Pick<typeof import("node:fs"), "readFileSync"> }} [opts]
 */
function readCrashConsent(dir, { fs = fsDefault } = {}) {
  let text;
  try {
    text = fs.readFileSync(consentPath(dir), "utf-8");
  } catch (err) {
    return /** @type {NodeJS.ErrnoException} */ (err)?.code === "ENOENT";
  }
  try {
    const parsed = JSON.parse(text);
    if (!parsed || typeof parsed !== "object") return false;
    // `enabled: false` is the opt-in era's "off"; an explicit off is honoured in either shape.
    return parsed.send !== false && parsed.enabled !== false;
  } catch {
    return false;
  }
}

/**
 * Persist the choice. Returns whether it stuck, so the UI need not lie.
 *
 * @param {string} dir
 * @param {boolean} send
 * @param {{ fs?: Pick<typeof import("node:fs"), "writeFileSync"> }} [opts]
 */
function writeCrashConsent(dir, send, { fs = fsDefault } = {}) {
  try {
    fs.writeFileSync(consentPath(dir), `${JSON.stringify({ send: send === true }, null, 2)}\n`, "utf-8");
    return true;
  } catch {
    return false;
  }
}

/**
 * Where reports go. MARKIE_CRASH_ENDPOINT points a test run at a local stand-in
 * (scripts/crash-check.mjs); only https, or http to this machine, is taken.
 */
function crashEndpoint(env = process.env) {
  const raw = typeof env?.MARKIE_CRASH_ENDPOINT === "string" ? env.MARKIE_CRASH_ENDPOINT.trim() : "";
  if (raw) {
    try {
      const url = new URL(raw);
      const local = url.hostname === "127.0.0.1" || url.hostname === "localhost" || url.hostname === "[::1]";
      if (url.protocol === "https:" || (url.protocol === "http:" && local)) return url.toString();
    } catch {
      // fall through to the real endpoint
    }
  }
  return wire.LITTLE_FRIEND.endpoint;
}

const tagWord = (v) =>
  typeof v === "string" && v ? v.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_+|_+$/g, "").slice(0, 32) : undefined;

function errorParts(detail) {
  if (detail instanceof Error) {
    return { name: detail.name, message: detail.message, stack: typeof detail.stack === "string" ? detail.stack : undefined };
  }
  if (detail && typeof detail === "object") {
    return {
      name: typeof detail.name === "string" ? detail.name : undefined,
      message: typeof detail.message === "string" ? detail.message : undefined,
      stack: typeof detail.stack === "string" ? detail.stack : undefined,
    };
  }
  if (typeof detail === "string") return { message: detail };
  return { message: detail === undefined ? "" : String(detail) };
}

/**
 * The report a logged failure becomes, or null for one that is not reported.
 *
 * Only crashes and uncaught errors are reported. Everything else main logs
 * (a failed export, a refused link, a slow window) stays in the local crash
 * log and nowhere else.
 */
function reportFor(kind, detail) {
  if (kind === "uncaughtException" || kind === "unhandledRejection") {
    return {
      failure: kind === "uncaughtException" ? "uncaught_exception" : "unhandled_rejection",
      process: "main",
      ...errorParts(detail),
    };
  }
  if (kind === "render-process-gone") {
    const reason = tagWord(detail?.reason);
    if (reason === "clean_exit") return null;
    return { failure: "renderer_gone", process: "renderer", reason, name: "RendererGone", message: "The renderer process is gone." };
  }
  if (kind === "child-process-gone") {
    const reason = tagWord(detail?.reason);
    // A clean exit is not a failure, and a kill is someone ending it on purpose.
    if (reason === "clean_exit" || reason === "killed") return null;
    const processType = tagWord(detail?.type) ?? "child";
    return { failure: "child_process_gone", process: processType, reason, name: "ChildProcessGone", message: `A ${processType} process is gone.` };
  }
  if (kind === "renderer") {
    // The renderer's error boundary and its window listeners (log-renderer-error).
    const parts = errorParts(detail);
    return {
      failure: detail?.source === "unhandledrejection" ? "unhandled_rejection" : "uncaught_exception",
      process: "renderer",
      ...parts,
    };
  }
  return null;
}

function readJson(fs, file) {
  try {
    return JSON.parse(fs.readFileSync(file, "utf-8"));
  } catch {
    return null;
  }
}

function writeJson(fs, file, value) {
  try {
    fs.writeFileSync(file, `${JSON.stringify(value)}\n`, "utf-8");
    return true;
  } catch {
    return false;
  }
}

function removeFile(fs, file) {
  try {
    fs.rmSync(file, { force: true });
  } catch {
    // nothing to remove, or nothing we can do about it
  }
}

/** Minidumps written at or after `since`, one folder level deep (Crashpad keeps them under completed/ or reports/). */
function dumpsSince(fs, dir, since) {
  const found = [];
  const visit = (folder, depth) => {
    let entries = [];
    try {
      entries = fs.readdirSync(folder, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const full = path.join(folder, entry.name);
      if (entry.isDirectory() && depth < 2) visit(full, depth + 1);
      else if (entry.isFile() && entry.name.endsWith(".dmp")) {
        try {
          const at = fs.statSync(full).mtimeMs;
          if (at >= since) found.push(at);
        } catch {
          // gone already
        }
      }
    }
  };
  if (dir) visit(dir, 0);
  return found.sort((a, b) => a - b);
}

/**
 * @param {{
 *   dir: string,
 *   context: () => {
 *     release: string, environment: string, os: string, arch?: string,
 *     home?: string, roots?: string[], test?: boolean, userAgent: string,
 *     app: { i: string, p: "macos", d: "desktop", v: string } | null,
 *   },
 *   fs?: typeof import("node:fs"),
 *   fetchImpl?: typeof fetch,
 *   endpoint?: string,
 *   now?: () => number,
 *   defer?: (fn: () => void) => void,
 * }} options
 */
function createCrashReporter(options) {
  const {
    dir,
    context,
    fs = fsDefault,
    fetchImpl = globalThis.fetch,
    endpoint = crashEndpoint(),
    now = () => Date.now(),
    defer = (fn) => setTimeout(fn, 0),
  } = options;
  const outbox = path.join(dir, OUTBOX_FILE);
  const session = path.join(dir, SESSION_FILE);
  const gate = wire.createReportGate();
  let seq = 0;
  let started = false;
  let sending = null;
  let flushQueued = false;

  const allowed = () => readCrashConsent(dir, { fs });

  function pending() {
    const list = readJson(fs, outbox);
    return Array.isArray(list) ? list.filter((e) => e && typeof e === "object" && typeof e.i === "string") : [];
  }

  /** Make, scrub and keep one report. Synchronous, so it is on disk before the process can die. */
  function record(report) {
    const ctx = context();
    const event = wire.buildErrorEvent(report, { ...ctx, app: "desktop", route: `/${report.process === "main" ? "main" : "renderer"}`, seq: seq++, now: now() });
    if (!gate.admit(wire.fingerprint(event))) return null;
    const list = [...pending(), event].slice(-wire.REPORT_LIMITS.outbox);
    writeJson(fs, outbox, list);
    return event;
  }

  function scheduleFlush() {
    if (flushQueued) return;
    flushQueued = true;
    defer(() => {
      flushQueued = false;
      void flush();
    });
  }

  /** Send what is waiting. Resolves to how many were taken; never rejects. */
  function flush() {
    if (sending) return sending;
    sending = (async () => {
      try {
        if (!allowed()) {
          removeFile(fs, outbox);
          return 0;
        }
        const events = pending().slice(0, wire.REPORT_LIMITS.perBatch);
        if (events.length === 0 || typeof fetchImpl !== "function") return 0;
        const ctx = context();
        const body = JSON.stringify(wire.buildBatch(events, { app: ctx.app, sdk: "markie-desktop-1", test: ctx.test }));
        let status = 0;
        try {
          const res = await fetchImpl(endpoint, {
            method: "POST",
            // text/plain is what Little Friend's own SDKs send. No Origin header:
            // Node's fetch adds none, and an app block with one is refused.
            headers: { "content-type": "text/plain;charset=UTF-8", "user-agent": ctx.userAgent },
            body,
            signal: AbortSignal.timeout(SEND_TIMEOUT_MS),
          });
          status = Number(res?.status) || 0;
        } catch {
          // Offline, DNS gone, collector down. The reports stay for next time.
          return 0;
        }
        if (!wire.settled(status)) return 0;
        // Taken, or refused for good. Either way these are done; a report
        // captured while the request was in flight stays.
        const sent = new Set(events.map((e) => e.i));
        const left = pending().filter((e) => !sent.has(e.i));
        if (left.length) writeJson(fs, outbox, left);
        else removeFile(fs, outbox);
        if (left.length && status >= 200 && status < 300) scheduleFlush();
        return status >= 200 && status < 300 ? events.length : 0;
      } catch {
        return 0;
      } finally {
        sending = null;
      }
    })();
    return sending;
  }

  /** A failure main logged. Reported only when it is a crash or an uncaught error, and only when allowed. */
  function capture(kind, detail) {
    try {
      if (!allowed()) return;
      const report = reportFor(kind, detail);
      if (!report) return;
      if (record({ ...report, at: now() })) scheduleFlush();
    } catch {
      // Never let the reporter become the crash.
    }
  }

  /**
   * At launch: report a main-process crash the last session could not, then
   * mark this session as running. Call once, after userData is real.
   *
   * @param {{ dumpsDir?: string, version: string }} opts
   */
  function startSession({ dumpsDir, version }) {
    try {
      const last = readJson(fs, session);
      if (last && typeof last.startedAt === "number" && allowed()) {
        const dumps = dumpsSince(fs, dumpsDir, last.startedAt);
        if (dumps.length > 0) {
          const ctx = context();
          const release = typeof last.version === "string" ? last.version : ctx.release;
          const event = wire.buildErrorEvent(
            { failure: "main_crash", process: "main", name: "MainProcessCrash", message: "The main process crashed.", at: dumps[0] },
            { ...ctx, release, app: "desktop", route: "/main", seq: seq++, now: now() }
          );
          if (gate.admit(wire.fingerprint(event))) writeJson(fs, outbox, [...pending(), event].slice(-wire.REPORT_LIMITS.outbox));
        }
      }
      started = writeJson(fs, session, { startedAt: now(), version });
    } catch {
      // A missed crash is not worth a broken launch.
    }
  }

  /** A clean quit: nothing crashed this session. A process that never started one (a second instance) leaves the marker alone. */
  function endSession() {
    if (started) removeFile(fs, session);
  }

  /** The user turned reports off: drop everything waiting. */
  function discard() {
    removeFile(fs, outbox);
  }

  return { capture, flush, startSession, endSession, discard, pending, get sentThisLaunch() { return gate.count; } };
}

module.exports = {
  CONSENT_FILE,
  OUTBOX_FILE,
  SESSION_FILE,
  consentPath,
  crashEndpoint,
  createCrashReporter,
  readCrashConsent,
  reportFor,
  writeCrashConsent,
};
