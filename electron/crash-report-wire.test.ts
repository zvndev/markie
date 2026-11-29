import { describe, it, expect } from "vitest";
import {
  APP_IDS,
  buildBatch,
  buildErrorEvent,
  bundleFile,
  createReportGate,
  encodeStack,
  errorName,
  fingerprint,
  LITTLE_FRIEND,
  parseStack,
  randomId,
  REPORT_LIMITS,
  scrubMessage,
  settled,
} from "./crash-report-wire.mjs";

const home = "/Users/someone";
const repo = "/Users/someone/Code/markie";

const context = (over: Record<string, unknown> = {}) => ({
  release: "0.10.0",
  environment: "stable",
  app: "desktop" as const,
  os: "macos",
  arch: "x64",
  home,
  roots: [repo],
  route: "/renderer",
  seq: 3,
  now: Date.parse("2026-11-28T12:00:00Z"),
  ...over,
});

describe("scrubMessage", () => {
  it("never keeps a document's path or its name", () => {
    // In a local-first editor a file name is the user's data: "Q3 salary review.md"
    // says nothing about a bug that "[path]" does not.
    const out = scrubMessage(`ENOENT: no such file or directory, open '${home}/Desktop/Q3 salary review.md'`, { home });
    expect(out).not.toContain("salary");
    expect(out).not.toContain("Desktop");
    expect(out).not.toContain("someone");
    expect(out).toContain("ENOENT");
  });

  it("removes unquoted paths too, every one in the line", () => {
    const out = scrubMessage(`copy ${home}/a/one.md to /Volumes/Work/b/two.md failed`, { home });
    expect(out).toBe("copy [path] to [path] failed");
  });

  it("takes a path whole when its folders or its file name hold spaces", () => {
    expect(scrubMessage("ENOENT: /Volumes/Work/My Docs/Q3 salary review.md not found", {})).toBe("ENOENT: [path] not found");
  });

  it("stays fast on a long hostile message", () => {
    const hostile = `/${"a b/".repeat(500)}${"x ".repeat(500)}`;
    const started = performance.now();
    scrubMessage(hostile, { home });
    expect(performance.now() - started).toBeLessThan(500);
  });

  it("removes Windows and file:// paths", () => {
    expect(scrubMessage("EPERM: C:\\Users\\Mary Jane\\Documents\\notes.md", {})).not.toMatch(/Mary|notes/);
    expect(scrubMessage("Error loading file:///Users/kirby/Desktop/Q3.md", {})).not.toMatch(/kirby|Q3/);
  });

  it("keeps a file inside the app bundle, as the bundle-relative path", () => {
    const out = scrubMessage(`Cannot find module ${repo}/electron/missing.js`, { home, roots: [repo] });
    expect(out).toBe("Cannot find module /electron/missing.js");
    expect(scrubMessage("failed at app://markie/assets/index-Bk3x9.js", {})).toBe("failed at /assets/index-Bk3x9.js");
  });

  it("hides quoted text, which is where document content turns up", () => {
    const out = scrubMessage(`Unexpected token in "my secret plans for March"`, {});
    expect(out).toBe("Unexpected token in [string]");
  });

  it("keeps an ordinary message as it is", () => {
    const text = "Cannot read properties of undefined (reading role)";
    expect(scrubMessage(text, { home })).toBe(text);
  });

  it("removes emails, ids, addresses and long numbers", () => {
    const out = scrubMessage(
      "share failed for jane@example.com doc 3f2a9c1e-1d2b-4c3d-9e8f-0a1b2c3d4e5f from 192.168.1.20 code 123456789",
      {}
    );
    expect(out).toBe("share failed for [email] doc [id] from [ip] code [number]");
  });

  it("removes the user's short name only as a whole word", () => {
    const out = scrubMessage("markdown parse failed for mark", { home: "/Users/mark" });
    expect(out).toBe("markdown parse failed for [user]");
  });

  it("drops a URL that is not the app's own", () => {
    expect(scrubMessage("fetch https://api.markiedocs.com/api/docs/abc?token=x failed", {})).toBe("fetch [url] failed");
  });

  it("caps the length without leaving half a placeholder", () => {
    const out = scrubMessage(`${"x ".repeat(98)}${home}/a/b.md`, { home });
    expect(out.length).toBeLessThanOrEqual(REPORT_LIMITS.maxMessageLength);
    expect(out).not.toMatch(/\[[a-z]*$/);
  });

  it("is empty for nothing", () => {
    expect(scrubMessage(undefined)).toBe("");
    expect(scrubMessage("")).toBe("");
  });
});

describe("bundleFile", () => {
  it("keeps the path of the app's own URLs", () => {
    expect(bundleFile("app://markie/assets/index-abc.js")).toBe("/assets/index-abc.js");
    expect(bundleFile("capacitor://localhost/assets/index-abc.js")).toBe("/assets/index-abc.js");
    expect(bundleFile("https://localhost/assets/index-abc.js")).toBe("/assets/index-abc.js");
    expect(bundleFile("http://localhost:3000/src/app/page.tsx?t=1712")).toBe("/src/app/page.tsx");
  });

  it("keeps the part of a packaged file after app.asar", () => {
    expect(bundleFile("/Applications/Markie.app/Contents/Resources/app.asar/electron/main.js")).toBe("/electron/main.js");
    expect(bundleFile("C:\\Users\\Mary\\AppData\\Local\\Programs\\Markie\\resources\\app.asar\\electron\\main.js")).toBe(
      "/electron/main.js"
    );
  });

  it("keeps a dev build's file relative to the app folder", () => {
    expect(bundleFile(`${repo}/electron/main.js`, { roots: [repo] })).toBe("/electron/main.js");
    expect(bundleFile(`http://localhost:5173/@fs${repo}/src/lib/x.ts`, { roots: [repo] })).toBe("/src/lib/x.ts");
  });

  it("turns every other file into a placeholder", () => {
    expect(bundleFile(`${home}/Desktop/notes.md`, { roots: [repo] })).toBe("[other source]");
    expect(bundleFile("file:///Users/someone/Desktop/notes.md")).toBe("[other source]");
    expect(bundleFile("node:internal/process/task_queues")).toBe("[other source]");
    expect(bundleFile("https://example.com/x.js")).toBe("[other host]");
    expect(bundleFile(`http://localhost:5173/@fs${home}/Desktop/notes.md`, { roots: [repo] })).toBe("[other source]");
  });

  it("refuses a bundle path with a segment that is not code-shaped", () => {
    expect(bundleFile("app://markie/docs/Q3 salary review.md")).toBe("[other source]");
  });
});

describe("parseStack", () => {
  const stack = [
    "TypeError: boom",
    "    at ShareBanner (app://markie/assets/index-abc.js:12:34)",
    "    at app://markie/assets/vendor-def.js:5:6",
    `    at read (${home}/Documents/notes.md:1:1)`,
    "    at processTicksAndRejections (node:internal/process/task_queues:95:5)",
  ].join("\n");

  it("reads frames innermost first, as [function, file, line, column]", () => {
    expect(parseStack(stack, { roots: [repo] })).toEqual([
      ["ShareBanner", "/assets/index-abc.js", 12, 34],
      [null, "/assets/vendor-def.js", 5, 6],
      ["read", "[other source]", 1, 1],
      ["processTicksAndRejections", "[other source]", 95, 5],
    ]);
  });

  it("never carries a user's path in any frame", () => {
    expect(JSON.stringify(parseStack(stack))).not.toMatch(/someone|Documents|notes/);
  });

  it("reads Safari's fn@url frames", () => {
    expect(parseStack("render@capacitor://localhost/assets/index-abc.js:3:9")).toEqual([
      ["render", "/assets/index-abc.js", 3, 9],
    ]);
  });

  it("is empty for a stack with no frames", () => {
    expect(parseStack("just a message")).toEqual([]);
    expect(parseStack(undefined)).toEqual([]);
  });

  it("encodes within the size limit by leaving out the outermost frames", () => {
    const many = Array.from({ length: 30 }, (_, i) => [`fn${"x".repeat(100)}${i}`, "/assets/a.js", i, 1]);
    const text = encodeStack(many as never)!;
    expect(text.length).toBeLessThanOrEqual(REPORT_LIMITS.maxStackJson);
    expect(JSON.parse(text)[0][0]).toContain("fn");
  });
});

describe("errorName", () => {
  it("takes the type from the error or the stack's first line", () => {
    expect(errorName("RangeError", "")).toBe("RangeError");
    expect(errorName(undefined, "TypeError: boom\n at x")).toBe("TypeError");
    expect(errorName(undefined, "not a type at all: x")).toBe("");
  });
});

describe("buildErrorEvent", () => {
  const report = {
    failure: "uncaught_exception",
    process: "renderer",
    name: "TypeError",
    message: `Cannot open '${home}/Desktop/Q3 salary review.md'`,
    stack: "TypeError: x\n    at ShareBanner (app://markie/assets/index-abc.js:12:34)",
    at: Date.parse("2026-11-28T11:59:00Z"),
  };

  it("is a Little Friend $error event with only scrubbed fields", () => {
    const e = buildErrorEvent(report, context());
    expect(e).toMatchObject({ n: "$error", q: 3, u: "/renderer", t: report.at });
    expect(e.i).toMatch(/^[A-Za-z0-9_-]{8,32}$/);
    expect(e.p).toEqual({
      kind: "error",
      name: "TypeError",
      msg: "Cannot open [string]",
      src: "/assets/index-abc.js",
      ln: 12,
      col: 34,
      stk: JSON.stringify([["ShareBanner", "/assets/index-abc.js", 12, 34]]),
      rel: "0.10.0",
      env: "stable",
      tags: { failure: "uncaught_exception", process: "renderer", app: "desktop", os: "macos", arch: "x64" },
    });
    expect(JSON.stringify(e)).not.toMatch(/someone|salary|Desktop/);
  });

  it("sends an unhandled rejection as kind rejection", () => {
    expect(buildErrorEvent({ ...report, failure: "unhandled_rejection" }, context()).p.kind).toBe("rejection");
  });

  it("names a failure with no message or type", () => {
    const e = buildErrorEvent({ failure: "renderer_gone" }, context());
    expect(e.p.msg).toBe("renderer_gone");
  });

  it("sends an old crash as of now, because the collector refuses anything a day old", () => {
    const now = Date.parse("2026-11-28T12:00:00Z");
    const e = buildErrorEvent({ ...report, at: now - 3 * 24 * 3600 * 1000 }, context({ now }));
    expect(e.t).toBe(now);
  });

  it("keeps only tag values that are short lowercase words", () => {
    const e = buildErrorEvent({ ...report, reason: "Crashed Hard!" }, context({ arch: "x64" }));
    expect(e.p.tags).not.toHaveProperty("reason");
  });

  it("leaves out a release or environment that does not fit the rules", () => {
    const e = buildErrorEvent(report, context({ release: "0.10.0 with spaces", environment: "prod" }));
    expect(e.p).not.toHaveProperty("rel");
    expect(e.p).not.toHaveProperty("env");
  });
});

describe("buildBatch", () => {
  it("is an aggregate batch with the public site key and the app block", () => {
    const event = buildErrorEvent({ failure: "main_crash", name: "MainProcessCrash" }, context());
    const app = { i: APP_IDS.desktop, p: "macos" as const, d: "desktop" as const, v: "0.10.0" };
    expect(buildBatch([event], { app, sdk: "markie-desktop-1", test: true })).toEqual({
      v: 1,
      k: LITTLE_FRIEND.siteKey,
      m: "a",
      sv: "markie-desktop-1",
      d: 1,
      a: app,
      e: [event],
    });
  });

  it("sends no app block when there is no app platform for the OS", () => {
    const batch = buildBatch([], { app: null, sdk: "markie-desktop-1" });
    expect(batch).not.toHaveProperty("a");
    expect(batch).not.toHaveProperty("d");
  });

  it("never holds more events than the collector keeps", () => {
    const events = Array.from({ length: 15 }, () => buildErrorEvent({ failure: "main_crash" }, context()));
    expect(buildBatch(events, { app: null, sdk: "x" }).e).toHaveLength(REPORT_LIMITS.perBatch);
  });
});

describe("the per-launch gate", () => {
  it("lets each fingerprint through once", () => {
    const gate = createReportGate();
    const a = buildErrorEvent({ failure: "uncaught_exception", name: "TypeError", message: "boom 1" }, context());
    const b = buildErrorEvent({ failure: "uncaught_exception", name: "TypeError", message: "boom 2" }, context());
    // Numbers are left out of the fingerprint, so "boom 1" and "boom 2" are one error.
    expect(fingerprint(a)).toBe(fingerprint(b));
    expect(gate.admit(fingerprint(a))).toBe(true);
    expect(gate.admit(fingerprint(b))).toBe(false);
  });

  it("caps the reports in one launch", () => {
    const gate = createReportGate({ perLaunch: 3 });
    const admitted = ["a", "b", "c", "d", "e"].filter((fp) => gate.admit(fp));
    expect(admitted).toEqual(["a", "b", "c"]);
    expect(gate.count).toBe(3);
  });
});

describe("helpers", () => {
  it("makes ids the collector accepts", () => {
    const ids = new Set(Array.from({ length: 50 }, randomId));
    expect(ids.size).toBe(50);
    for (const id of ids) expect(id).toMatch(/^[A-Za-z0-9_-]{8,32}$/);
  });

  it("treats 2xx and permanent refusals as settled, and retries the rest", () => {
    expect([202, 400, 403, 413].map(settled)).toEqual([true, true, true, true]);
    expect([0, 408, 429, 500, 503].map(settled)).toEqual([false, false, false, false, false]);
  });
});

describe("Safari frames", () => {
  it("keeps the file of top-level code", () => {
    expect(parseStack("global code@capacitor://localhost/assets/index-abc.js:1:2")).toEqual([
      [null, "/assets/index-abc.js", 1, 2],
    ]);
  });
});
