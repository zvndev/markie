import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  CONSENT_FILE,
  OUTBOX_FILE,
  SESSION_FILE,
  crashEndpoint,
  createCrashReporter,
  readCrashConsent,
  reportFor,
  writeCrashConsent,
} from "./crash-reporting.js";
import { LITTLE_FRIEND } from "./crash-report-wire.mjs";

let dir: string;
beforeEach(() => {
  dir = fs.mkdtempSync(path.join(os.tmpdir(), "markie-crash-reports-"));
});
afterEach(() => {
  fs.rmSync(dir, { recursive: true, force: true });
});

const HOME = "/Users/someone";
const context = () => ({
  release: "0.10.0",
  environment: "stable",
  os: "macos",
  arch: "x64",
  home: HOME,
  roots: ["/Applications/Markie.app/Contents/Resources/app.asar"],
  test: true,
  userAgent: "Markie/0.10.0 (macOS)",
  app: { i: "com.zvn.markie", p: "macos" as const, d: "desktop" as const, v: "0.10.0" },
});

function accepting(status = 202) {
  return vi.fn<typeof fetch>(async () => ({ status, ok: status < 300 }) as Response);
}

function reporter(over: Partial<Parameters<typeof createCrashReporter>[0]> = {}) {
  // `defer` runs the flush on demand, so a test decides when the send happens.
  const queued: Array<() => void> = [];
  const r = createCrashReporter({
    dir,
    context,
    fetchImpl: accepting(),
    endpoint: "https://collector.test/v1/e",
    defer: (fn) => void queued.push(fn),
    ...over,
  });
  return Object.assign(r, { queued });
}

const outbox = () => {
  try {
    return JSON.parse(fs.readFileSync(path.join(dir, OUTBOX_FILE), "utf-8"));
  } catch {
    return null;
  }
};

describe("readCrashConsent", () => {
  it("is on until the user turns it off", () => {
    expect(readCrashConsent(dir)).toBe(true);
  });

  it("is off once the user turned it off, and on again when they turn it back", () => {
    expect(writeCrashConsent(dir, false)).toBe(true);
    expect(readCrashConsent(dir)).toBe(false);
    expect(writeCrashConsent(dir, true)).toBe(true);
    expect(readCrashConsent(dir)).toBe(true);
  });

  it("honours an off from the opt-in era", () => {
    fs.writeFileSync(path.join(dir, CONSENT_FILE), JSON.stringify({ enabled: false }));
    expect(readCrashConsent(dir)).toBe(false);
  });

  it("reads a damaged choice as off, since it may have been an off", () => {
    for (const bad of ["{not json", "null", "42"]) {
      fs.writeFileSync(path.join(dir, CONSENT_FILE), bad);
      expect(readCrashConsent(dir)).toBe(false);
    }
  });

  it("says when the choice could not be saved", () => {
    expect(writeCrashConsent(path.join(dir, "missing", "deeper"), false)).toBe(false);
  });
});

describe("crashEndpoint", () => {
  it("is Little Friend's collector", () => {
    expect(crashEndpoint({})).toBe(LITTLE_FRIEND.endpoint);
  });

  it("takes a local stand-in for a test run, and nothing insecure off this machine", () => {
    expect(crashEndpoint({ MARKIE_CRASH_ENDPOINT: "http://127.0.0.1:4555/v1/e" })).toBe("http://127.0.0.1:4555/v1/e");
    expect(crashEndpoint({ MARKIE_CRASH_ENDPOINT: "http://evil.test/v1/e" })).toBe(LITTLE_FRIEND.endpoint);
    expect(crashEndpoint({ MARKIE_CRASH_ENDPOINT: "nonsense" })).toBe(LITTLE_FRIEND.endpoint);
  });
});

describe("reportFor", () => {
  it("reports main's uncaught exceptions and rejections", () => {
    expect(reportFor("uncaughtException", new TypeError("boom"))).toMatchObject({
      failure: "uncaught_exception",
      process: "main",
      name: "TypeError",
      message: "boom",
    });
    expect(reportFor("unhandledRejection", new Error("nope"))?.failure).toBe("unhandled_rejection");
  });

  it("reports a renderer or child process that is gone, but not a clean exit", () => {
    expect(reportFor("render-process-gone", { reason: "crashed", exitCode: 11 })).toMatchObject({
      failure: "renderer_gone",
      reason: "crashed",
    });
    expect(reportFor("render-process-gone", { reason: "clean-exit" })).toBe(null);
    expect(reportFor("child-process-gone", { type: "GPU", reason: "oom" })).toMatchObject({
      failure: "child_process_gone",
      process: "gpu",
      reason: "oom",
    });
    expect(reportFor("child-process-gone", { type: "Utility", reason: "killed" })).toBe(null);
  });

  it("reports the renderer's uncaught errors, by kind", () => {
    expect(reportFor("renderer", { source: "react", message: "x", stack: "Error: x" })?.failure).toBe("uncaught_exception");
    expect(reportFor("renderer", { source: "unhandledrejection", message: "x" })?.failure).toBe("unhandled_rejection");
  });

  it("keeps everything else main logs on this machine", () => {
    for (const kind of ["open-external-failed", "snapshot-failed", "ipc:export-pdf", "window-unresponsive", "mdindex-truncated"]) {
      expect(reportFor(kind, new Error("x"))).toBe(null);
    }
  });
});

describe("createCrashReporter", () => {
  it("keeps a report on disk before it tries to send, already scrubbed", () => {
    const r = reporter();
    r.capture("uncaughtException", new Error(`ENOENT: ${HOME}/Desktop/Q3 salary review.md`));
    const kept = outbox();
    expect(kept).toHaveLength(1);
    expect(kept[0]).toMatchObject({ n: "$error", u: "/main" });
    expect(JSON.stringify(kept)).not.toMatch(/someone|salary|Desktop/);
    expect(r.queued).toHaveLength(1);
  });

  it("sends a Little Friend batch with no Origin and a clear user agent, then empties the outbox", async () => {
    const fetchImpl = accepting(202);
    const r = reporter({ fetchImpl });
    r.capture("uncaughtException", new TypeError("boom"));
    await expect(r.flush()).resolves.toBe(1);
    const [url, init] = fetchImpl.mock.calls[0];
    expect(url).toBe("https://collector.test/v1/e");
    const headers = init!.headers as Record<string, string>;
    expect(Object.keys(headers).map((k) => k.toLowerCase())).not.toContain("origin");
    expect(headers["user-agent"]).toBe("Markie/0.10.0 (macOS)");
    const batch = JSON.parse(String(init!.body));
    expect(batch).toMatchObject({ v: 1, k: LITTLE_FRIEND.siteKey, m: "a", d: 1, a: { i: "com.zvn.markie", p: "macos" } });
    expect(batch.e).toHaveLength(1);
    expect(batch.e[0].p).toMatchObject({ kind: "error", name: "TypeError", msg: "boom", rel: "0.10.0", env: "stable" });
    expect(outbox()).toBe(null);
  });

  it("keeps the reports when the network fails, for the next try", async () => {
    const fetchImpl = vi.fn<typeof fetch>(async () => {
      throw new Error("offline");
    });
    const r = reporter({ fetchImpl });
    r.capture("uncaughtException", new Error("boom"));
    await expect(r.flush()).resolves.toBe(0);
    expect(outbox()).toHaveLength(1);
  });

  it("keeps them on a server error and drops them on a permanent refusal", async () => {
    const r = reporter({ fetchImpl: accepting(503) });
    r.capture("uncaughtException", new Error("boom"));
    await r.flush();
    expect(outbox()).toHaveLength(1);
    const again = reporter({ fetchImpl: accepting(400) });
    await again.flush();
    expect(outbox()).toBe(null);
  });

  it("sends a report left by the last launch", async () => {
    reporter({ fetchImpl: vi.fn<typeof fetch>(async () => { throw new Error("offline"); }) }).capture("uncaughtException", new Error("boom"));
    const fetchImpl = accepting();
    await expect(reporter({ fetchImpl }).flush()).resolves.toBe(1);
    expect(fetchImpl).toHaveBeenCalledTimes(1);
  });

  it("sends each error once per launch, and no more than ten in all", () => {
    const r = reporter();
    for (let i = 0; i < 5; i++) r.capture("uncaughtException", new Error("same thing"));
    expect(outbox()).toHaveLength(1);
    for (let i = 0; i < 30; i++) r.capture("uncaughtException", new Error(`different ${"x".repeat(i)}`));
    expect(r.sentThisLaunch).toBe(10);
    expect(outbox()).toHaveLength(10);
  });

  it("sends nothing once the user turned reports off, and drops what was waiting", async () => {
    const fetchImpl = accepting();
    const r = reporter({ fetchImpl });
    r.capture("uncaughtException", new Error("before"));
    writeCrashConsent(dir, false);
    r.discard();
    r.capture("uncaughtException", new Error("after"));
    await r.flush();
    expect(fetchImpl).not.toHaveBeenCalled();
    expect(outbox()).toBe(null);
  });

  it("never throws, whatever it is handed", async () => {
    const r = reporter({ fs: { ...fs, writeFileSync: () => { throw new Error("disk full"); } } as typeof fs });
    expect(() => r.capture("uncaughtException", undefined)).not.toThrow();
    expect(() => r.capture("renderer", { message: 42 })).not.toThrow();
    await expect(r.flush()).resolves.toBe(0);
  });

  describe("a native crash in the last session", () => {
    const dumps = () => path.join(dir, "Crashpad", "completed");

    it("is reported at the next launch when a minidump was left behind", async () => {
      fs.mkdirSync(dumps(), { recursive: true });
      fs.writeFileSync(path.join(dir, SESSION_FILE), JSON.stringify({ startedAt: Date.now() - 60_000, version: "0.9.9" }));
      fs.writeFileSync(path.join(dumps(), "abc.dmp"), "minidump");
      const fetchImpl = accepting();
      const r = reporter({ fetchImpl });
      r.startSession({ dumpsDir: path.join(dir, "Crashpad"), version: "0.10.0" });
      await r.flush();
      const event = JSON.parse(String(fetchImpl.mock.calls[0][1]!.body)).e[0];
      expect(event.p).toMatchObject({ name: "MainProcessCrash", rel: "0.9.9", tags: { failure: "main_crash", process: "main" } });
      // The minidump itself stays on this machine.
      expect(String(fetchImpl.mock.calls[0][1]!.body)).not.toContain("minidump");
    });

    it("is not assumed from an unclean exit alone", async () => {
      fs.writeFileSync(path.join(dir, SESSION_FILE), JSON.stringify({ startedAt: Date.now() - 60_000, version: "0.9.9" }));
      const fetchImpl = accepting();
      const r = reporter({ fetchImpl });
      r.startSession({ dumpsDir: path.join(dir, "Crashpad"), version: "0.10.0" });
      await r.flush();
      expect(fetchImpl).not.toHaveBeenCalled();
    });

    it("leaves the marker alone in a process that never started a session", () => {
      const first = reporter();
      first.startSession({ version: "0.10.0" });
      reporter().endSession();
      expect(fs.existsSync(path.join(dir, SESSION_FILE))).toBe(true);
      first.endSession();
      expect(fs.existsSync(path.join(dir, SESSION_FILE))).toBe(false);
    });
  });
});
