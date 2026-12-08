import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";
import {
  crashRequest,
  createMobileCrashReporter,
  installCrashReports,
  readCrashReportsOn,
  writeCrashReportsOn,
  type CrashStorage,
  type MobileContext,
} from "../src/lib/crash-reports";
import { CRASH_REPORTS_COPY, CRASH_REPORTS_LABEL } from "../src/components/crash-reports-setting";

function memory(): CrashStorage & { map: Map<string, string> } {
  const map = new Map<string, string>();
  return {
    map,
    getItem: (k) => map.get(k) ?? null,
    setItem: (k, v) => void map.set(k, String(v)),
    removeItem: (k) => void map.delete(k),
  };
}

const ctx: MobileContext = { platform: "ios", device: "mobile", version: "0.4.0", test: true };

function reporter(storage = memory(), status = 202) {
  const send = vi.fn(async (_request: ReturnType<typeof crashRequest>) => ({ status }));
  const r = createMobileCrashReporter({ storage, context: () => ctx, send, defer: () => undefined });
  return { r, send, storage };
}

describe("the switch", () => {
  it("is on until the person turns it off", () => {
    const storage = memory();
    expect(readCrashReportsOn(storage)).toBe(true);
    expect(writeCrashReportsOn(false, storage)).toBe(true);
    expect(readCrashReportsOn(storage)).toBe(false);
    expect(writeCrashReportsOn(true, storage)).toBe(true);
    expect(readCrashReportsOn(storage)).toBe(true);
  });

  it("reads storage it cannot open as off, since it might hold an off", () => {
    expect(readCrashReportsOn(null)).toBe(false);
    const broken = { ...memory(), getItem: () => { throw new Error("locked"); } };
    expect(readCrashReportsOn(broken)).toBe(false);
  });

  it("says plainly what is sent and what never is", () => {
    expect(CRASH_REPORTS_LABEL).toBe("Send crash and error reports");
    expect(CRASH_REPORTS_COPY).toMatch(/type and message/);
    expect(CRASH_REPORTS_COPY).toMatch(/never sends your documents, their text, their names or file paths, or anything about your account/);
  });
});

describe("the request", () => {
  it("goes to Little Friend with the app block and no Origin header", () => {
    const req = crashRequest([], ctx);
    expect(req.url).toBe("https://in.littlefriend.io/v1/e");
    expect(Object.keys(req.headers).map((k) => k.toLowerCase())).not.toContain("origin");
    expect(req.headers["user-agent"]).toBe("Markie/0.4.0 (iOS)");
    expect(req.disableRedirects).toBe(true);
    const batch = JSON.parse(req.data);
    expect(batch).toMatchObject({ v: 1, m: "a", d: 1, a: { i: "com.zvn.markie.mobile", p: "ios", d: "mobile", v: "0.4.0" } });
  });

  it("names Android as Android", () => {
    const req = crashRequest([], { ...ctx, platform: "android", device: "tablet", test: false });
    expect(JSON.parse(req.data).a).toEqual({ i: "com.zvn.markie.mobile", p: "android", d: "tablet", v: "0.4.0" });
    expect(JSON.parse(req.data)).not.toHaveProperty("d");
  });

  it("never goes through the web view's fetch, which would carry the web view's Origin", () => {
    const source = readFileSync(new URL("../src/lib/crash-reports.ts", import.meta.url), "utf8");
    expect(source).not.toMatch(/\bfetch\s*\(/);
    expect(source).not.toMatch(/XMLHttpRequest|sendBeacon/);
    const main = readFileSync(new URL("../src/main.tsx", import.meta.url), "utf8");
    expect(main).toMatch(/send: \(request\) => CapacitorHttp\.request\(request\)/);
  });
});

describe("the reporter", () => {
  it("keeps a scrubbed report, sends it, and empties the outbox", async () => {
    const { r, send } = reporter();
    const err = new Error("ENOENT: /var/mobile/Containers/Data/Application/1F2E/Documents/Q3 salary.md");
    err.stack = "open@capacitor://localhost/assets/index-Bk3x9.js:3:9\nglobal code@capacitor://localhost/assets/index-Bk3x9.js:1:2";
    r.capture(err, "uncaught_exception");
    expect(r.pending()).toHaveLength(1);
    expect(JSON.stringify(r.pending())).not.toMatch(/salary|Containers/);
    await expect(r.flush()).resolves.toBe(1);
    const batch = JSON.parse(send.mock.calls[0][0].data);
    expect(batch.e[0]).toMatchObject({ n: "$error", u: "/app" });
    expect(batch.e[0].p).toMatchObject({
      kind: "error",
      src: "/assets/index-Bk3x9.js",
      rel: "0.4.0",
      env: "development",
      tags: { failure: "uncaught_exception", process: "app", app: "mobile", os: "ios" },
    });
    expect(r.pending()).toEqual([]);
  });

  it("sends an unhandled rejection as one", async () => {
    const { r, send } = reporter();
    r.capture(new Error("nope"), "unhandled_rejection");
    await r.flush();
    expect(JSON.parse(send.mock.calls[0][0].data).e[0].p.kind).toBe("rejection");
  });

  it("keeps the reports when there is no network, for the next launch", async () => {
    const storage = memory();
    const offline = createMobileCrashReporter({
      storage,
      context: () => ctx,
      send: async () => { throw new Error("offline"); },
      defer: () => undefined,
    });
    offline.capture(new Error("boom"), "uncaught_exception");
    await expect(offline.flush()).resolves.toBe(0);
    const { r, send } = reporter(storage);
    await expect(r.flush()).resolves.toBe(1);
    expect(send).toHaveBeenCalledTimes(1);
  });

  it("sends each error once per launch, and at most ten", () => {
    const { r } = reporter();
    for (let i = 0; i < 5; i++) r.capture(new Error("same"), "uncaught_exception");
    expect(r.pending()).toHaveLength(1);
    for (let i = 0; i < 20; i++) r.capture(new Error(`different ${"x".repeat(i)}`), "uncaught_exception");
    expect(r.pending()).toHaveLength(10);
  });

  it("stops at once when the switch goes off, and deletes what was waiting", async () => {
    const { r, send, storage } = reporter();
    r.capture(new Error("before"), "uncaught_exception");
    writeCrashReportsOn(false, storage);
    expect(r.pending()).toEqual([]);
    r.capture(new Error("after"), "uncaught_exception");
    await r.flush();
    expect(send).not.toHaveBeenCalled();
  });

  it("never throws", async () => {
    const storage = { ...memory(), setItem: () => { throw new Error("full"); } };
    const { r } = reporter(storage);
    expect(() => r.capture(undefined, "uncaught_exception")).not.toThrow();
    expect(() => r.capture({ weird: true }, "unhandled_rejection")).not.toThrow();
    await expect(r.flush()).resolves.toBe(0);
  });
});

describe("installCrashReports", () => {
  it("installs nothing in a browser", () => {
    const target = { addEventListener: vi.fn() };
    const send = vi.fn();
    expect(installCrashReports({ native: false, platform: "web", version: () => "0.4.0", test: false, send, target })).toBe(null);
    expect(installCrashReports({ native: true, platform: "web", version: () => "0.4.0", test: false, send, target })).toBe(null);
    expect(target.addEventListener).not.toHaveBeenCalled();
    expect(send).not.toHaveBeenCalled();
  });
});
