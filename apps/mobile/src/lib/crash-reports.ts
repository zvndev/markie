// Crash and error reports from the phone, sent to Little Friend.
//
// The same reports, scrubbed by the same code, as the desktop app
// (electron/crash-report-wire.mjs). They go by default and stop the moment the
// person turns "Send crash and error reports" off in Settings. Only a native
// app sends them: in a browser (`npm run dev`) nothing is installed at all.
//
// Requests go through the platform's own HTTP stack (CapacitorHttp), never the
// web view's fetch. A fetch from the web view carries its Origin
// (capacitor://localhost, https://localhost), and Little Friend refuses an app
// report that has one: an Origin means a web page posing as an app.
//
// What the JavaScript layer can see is what gets reported: uncaught errors and
// unhandled rejections in the web view. A native crash (Swift, Kotlin, the web
// view's own process) never reaches this code.
import {
  APP_IDS,
  buildBatch,
  buildErrorEvent,
  createReportGate,
  fingerprint,
  LITTLE_FRIEND,
  REPORT_LIMITS,
  settled,
} from "../../../../electron/crash-report-wire.mjs";

type WireEvent = ReturnType<typeof buildErrorEvent>;

const CHOICE_KEY = "markie.mobile.crash-reports.v1";
const OUTBOX_KEY = "markie.mobile.crash-reports-pending.v1";
const TIMEOUT_MS = 15_000;

export type CrashStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

export function safeStorage(): CrashStorage | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

/** On unless the person turned it off. Storage that cannot be read might hold an off, so it reads as off. */
export function readCrashReportsOn(storage: CrashStorage | null = safeStorage()): boolean {
  if (!storage) return false;
  try {
    return storage.getItem(CHOICE_KEY) !== "off";
  } catch {
    return false;
  }
}

/** Persist the choice. Off also deletes what was waiting to be sent. Returns whether it stuck. */
export function writeCrashReportsOn(on: boolean, storage: CrashStorage | null = safeStorage()): boolean {
  if (!storage) return false;
  try {
    if (on) storage.removeItem(CHOICE_KEY);
    else {
      storage.setItem(CHOICE_KEY, "off");
      storage.removeItem(OUTBOX_KEY);
    }
    return true;
  } catch {
    return false;
  }
}

export interface MobileContext {
  platform: "ios" | "android";
  device: "mobile" | "tablet";
  version: string;
  /** Development builds are test traffic, kept out of every report. */
  test: boolean;
}

/** What the request looks like. Pure, so the no-Origin rule is a test, not a hope. */
export function crashRequest(events: WireEvent[], ctx: MobileContext, endpoint: string = LITTLE_FRIEND.endpoint) {
  return {
    method: "POST",
    url: endpoint,
    headers: {
      "content-type": "text/plain;charset=UTF-8",
      "cache-control": "no-store",
      "user-agent": `Markie/${ctx.version} (${ctx.platform === "ios" ? "iOS" : "Android"})`,
    },
    data: JSON.stringify(
      buildBatch(events, {
        app: { i: APP_IDS.mobile, p: ctx.platform, d: ctx.device, v: ctx.version },
        sdk: "markie-mobile-1",
        test: ctx.test,
      })
    ),
    disableRedirects: true,
    connectTimeout: TIMEOUT_MS,
    readTimeout: TIMEOUT_MS,
  };
}

export type CrashSend = (request: ReturnType<typeof crashRequest>) => Promise<{ status: number }>;

export interface MobileCrashReporter {
  /** An error the app saw. `failure` is how it surfaced. */
  capture(error: unknown, failure: "uncaught_exception" | "unhandled_rejection"): void;
  /** Send what is waiting. Resolves to how many were taken; never rejects. */
  flush(): Promise<number>;
  pending(): WireEvent[];
}

function errorParts(error: unknown): { name?: string; message?: string; stack?: string } {
  if (error instanceof Error) return { name: error.name, message: error.message, stack: error.stack };
  if (error && typeof error === "object") {
    const e = error as Record<string, unknown>;
    return {
      name: typeof e.name === "string" ? e.name : undefined,
      message: typeof e.message === "string" ? e.message : undefined,
      stack: typeof e.stack === "string" ? e.stack : undefined,
    };
  }
  return { message: typeof error === "string" ? error : String(error) };
}

export function createMobileCrashReporter(options: {
  storage: CrashStorage | null;
  context: () => MobileContext;
  send: CrashSend;
  endpoint?: string;
  now?: () => number;
  defer?: (fn: () => void) => void;
}): MobileCrashReporter {
  const { storage, context, send, endpoint, now = () => Date.now(), defer = (fn) => void setTimeout(fn, 0) } = options;
  const gate = createReportGate();
  let seq = 0;
  let sending: Promise<number> | null = null;
  let queued = false;

  function pending(): WireEvent[] {
    try {
      const list = JSON.parse(storage?.getItem(OUTBOX_KEY) ?? "[]");
      return Array.isArray(list) ? list.filter((e) => e && typeof e === "object" && typeof e.i === "string") : [];
    } catch {
      return [];
    }
  }

  function keep(list: WireEvent[]) {
    try {
      if (list.length) storage?.setItem(OUTBOX_KEY, JSON.stringify(list.slice(-REPORT_LIMITS.outbox)));
      else storage?.removeItem(OUTBOX_KEY);
    } catch {
      // A full or locked store loses the report, never the app.
    }
  }

  function schedule() {
    if (queued) return;
    queued = true;
    defer(() => {
      queued = false;
      void flush();
    });
  }

  function flush(): Promise<number> {
    if (sending) return sending;
    sending = (async () => {
      try {
        if (!readCrashReportsOn(storage)) {
          keep([]);
          return 0;
        }
        const events = pending().slice(0, REPORT_LIMITS.perBatch);
        if (events.length === 0) return 0;
        let status = 0;
        try {
          status = (await send(crashRequest(events, context(), endpoint))).status;
        } catch {
          return 0; // No network. The reports wait for the next try.
        }
        if (!settled(status)) return 0;
        const done = new Set(events.map((e) => e.i));
        const left = pending().filter((e) => !done.has(e.i));
        keep(left);
        const taken = status >= 200 && status < 300;
        if (left.length && taken) schedule();
        return taken ? events.length : 0;
      } catch {
        return 0;
      } finally {
        sending = null;
      }
    })();
    return sending;
  }

  function capture(error: unknown, failure: "uncaught_exception" | "unhandled_rejection") {
    try {
      if (!readCrashReportsOn(storage)) return;
      const ctx = context();
      const event = buildErrorEvent(
        { failure, process: "app", ...errorParts(error), at: now() },
        {
          release: ctx.version,
          environment: ctx.test ? "development" : "stable",
          app: "mobile",
          os: ctx.platform,
          route: "/app",
          seq: seq++,
          now: now(),
        }
      );
      if (!gate.admit(fingerprint(event))) return;
      keep([...pending(), event]);
      schedule();
    } catch {
      // Never let the reporter become the crash.
    }
  }

  return { capture, flush, pending };
}

let installed: MobileCrashReporter | null = null;

/** The reporter the app installed, for an error boundary that wants to report what it caught. */
export function crashReporter(): MobileCrashReporter | null {
  return installed;
}

/**
 * Start reporting on a phone. Does nothing in a browser.
 *
 * @param native Capacitor.isNativePlatform()
 */
export function installCrashReports({
  native,
  platform,
  version,
  test,
  send,
  target = typeof window === "undefined" ? null : window,
}: {
  native: boolean;
  platform: string;
  version: () => string;
  test: boolean;
  send: CrashSend;
  target?: Pick<Window, "addEventListener"> | null;
}): MobileCrashReporter | null {
  if (!native || (platform !== "ios" && platform !== "android") || !target) return null;
  const tablet = () => {
    try {
      return Math.min(window.screen.width, window.screen.height) >= 600;
    } catch {
      return false;
    }
  };
  const reporter = createMobileCrashReporter({
    storage: safeStorage(),
    send,
    context: () => ({ platform, device: tablet() ? "tablet" : "mobile", version: version(), test }),
  });
  target.addEventListener("error", (event) => {
    const e = event as ErrorEvent;
    reporter.capture(e.error ?? e.message, "uncaught_exception");
  });
  target.addEventListener("unhandledrejection", (event) => {
    reporter.capture((event as PromiseRejectionEvent).reason, "unhandled_rejection");
  });
  installed = reporter;
  // What an earlier launch could not send, once the app has settled.
  setTimeout(() => void reporter.flush(), 5000);
  return reporter;
}
