// Crash and error reports are for the desktop and mobile apps only. The web
// build (/app on markiedocs.com, vite.web.config.ts) is built from this same
// src/ tree, so the rule is pinned here: nothing under src/ may send a report
// itself. The renderer hands an error to the Electron bridge
// (window.electronAPI.logRendererError) and main decides; in a browser there
// is no bridge, so nothing leaves.
import { readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { LITTLE_FRIEND } from "../../electron/crash-report-wire.mjs";

const SRC = path.resolve(__dirname, "..");

function sources(dir: string): string[] {
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    const full = path.join(dir, name);
    if (statSync(full).isDirectory()) out.push(...sources(full));
    else if (/\.(?:[cm]?[jt]sx?)$/.test(name) && !/\.test\.[jt]sx?$/.test(name)) out.push(full);
  }
  return out;
}

describe("crash reports never come from the web build", () => {
  const files = sources(SRC).map((file) => ({ file: path.relative(SRC, file), text: readFileSync(file, "utf8") }));

  it("has renderer sources to check", () => {
    expect(files.length).toBeGreaterThan(100);
  });

  it("no renderer module imports the report builder or names Little Friend", () => {
    const offenders = files
      .filter(({ text }) =>
        /crash-report-wire|littlefriend|little-friend/i.test(text) ||
        text.includes(LITTLE_FRIEND.siteKey) ||
        text.includes(new URL(LITTLE_FRIEND.endpoint).host)
      )
      .map(({ file }) => file);
    expect(offenders).toEqual([]);
  });

  it("no renderer module reaches for Capacitor's native HTTP", () => {
    expect(files.filter(({ text }) => /@capacitor\//.test(text)).map(({ file }) => file)).toEqual([]);
  });

  it("the error boundary only hands errors to the Electron bridge", () => {
    const boundary = files.find(({ file }) => file === path.join("components", "error-boundary.tsx"))!.text;
    expect(boundary).toMatch(/electronAPI/);
    expect(boundary).toMatch(/\.logRendererError\?\.\(/);
    expect(boundary).not.toMatch(/\bfetch\s*\(|sendBeacon|XMLHttpRequest/);
  });
});
