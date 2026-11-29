#!/usr/bin/env node
// Proves the crash screen and the crash log in a real window.
//
// The crash screen is the one surface normal use never exercises, so it is the
// one most likely to be broken when it finally matters. This deliberately
// breaks the app three ways — a render error, a thrown error outside render,
// and an unhandled promise rejection — and checks that each is both shown to
// the user (where it blanks the window) and written down.
import { readFileSync } from "node:fs";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { createServer } from "node:net";
import { createServer as createHttpServer } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { requireElectronConsent } from "./lib/e2e-consent.mjs";
import { startRendererDev } from "./lib/renderer-dev.mjs";
import { launchElectron } from "./lib/electron-window.mjs";

// A real window on a real machine is a deliberate act; see the helper.
requireElectronConsent("crash-check", import.meta.url);


const root = path.resolve(new URL("..", import.meta.url).pathname);
const require = createRequire(path.join(root, "server", "package.json"));
const WebSocket = require("ws");
const artifactDir = path.join(root, ".autoloop", "runs", "crash-check");
let stopRenderer = () => {};
let closeWindow = async () => {};
const servers = [];
const tempPaths = [];
let debugOrigin = "";

await mkdir(artifactDir, { recursive: true });
const checks = [];
const check = (name, passed, detail = "") => {
  checks.push({ name, passed });
  process.stdout.write(
    `${passed ? "  ok  " : "  FAIL"} ${name}${detail ? `\n         ${detail}` : ""}\n`
  );
};

async function cleanup() {
  await closeWindow();
  stopRenderer();
  for (const server of servers) server.close();
  await Promise.all(tempPaths.map((p) => rm(p, { recursive: true, force: true }).catch(() => {})));
}
// A run killed outright cannot ask the window to quit, but each helper signals
// what it spawned from its own exit handler, which a bare signal would skip.
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.on(signal, () => process.exit(1));
}

async function waitFor(label, fn, timeoutMs = 40000) {
  const started = Date.now();
  let lastError;
  while (Date.now() - started < timeoutMs) {
    try {
      const v = await fn();
      if (v) return v;
    } catch (e) {
      lastError = e;
    }
    await new Promise((r) => setTimeout(r, 300));
  }
  throw new Error(`timed out waiting for ${label}${lastError ? `: ${lastError.message}` : ""}`);
}

async function pickPort() {
  return new Promise((res, rej) => {
    const s = createServer();
    s.once("error", rej);
    s.listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => res(port));
    });
  });
}

async function cdpConnect() {
  const targets = await (await fetch(`${debugOrigin}/json`)).json();
  const page = targets.find((t) => t.type === "page" && !t.url.startsWith("devtools://"));
  if (!page) return null;
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((res, rej) => {
    ws.on("open", res);
    ws.on("error", rej);
  });
  let nextId = 1;
  const pending = new Map();
  ws.on("message", (m) => {
    const msg = JSON.parse(m);
    if (msg.id && pending.has(msg.id)) {
      pending.get(msg.id)(msg);
      pending.delete(msg.id);
    }
  });
  const send = (method, params = {}) =>
    new Promise((res, rej) => {
      const id = nextId++;
      pending.set(id, (msg) => (msg.error ? rej(new Error(JSON.stringify(msg.error))) : res(msg.result)));
      ws.send(JSON.stringify({ id, method, params }));
    });
  const ev = async (expr) =>
    (await send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true }))
      ?.result?.value;
  return { send, ev, close: () => ws.close() };
}

const bodyHas = (text) =>
  `document.body.innerText.toLowerCase().includes(${JSON.stringify(text.toLowerCase())})`;

// The tree keeps the crash log as a text file (one line per record) and has
// no read-back IPC on purpose: a crashing renderer should not be asked to
// fetch its own post-mortem. The script owns --user-data-dir, so it reads the
// file directly.
let crashLogFile = null; // set in main() once the profile dir exists
function readCrashLogText() {
  try {
    return readFileSync(crashLogFile, "utf-8");
  } catch {
    return "";
  }
}

async function main() {
  const userDataDir = await mkdtemp(path.join(tmpdir(), "markie-crash-profile-"));
  // The app never sees the developer's real home: a fresh profile against a
  // real $HOME indexes, watches and registers things nobody asked for.
  const homeDir = await mkdtemp(path.join(tmpdir(), "markie-crash-home-"));
  tempPaths.push(homeDir);
  crashLogFile = path.join(userDataDir, "markie-crash.log");
  tempPaths.push(userDataDir);

  // Stand in for Little Friend's collector, so "what actually leaves the
  // machine" is something this check can read rather than assume.
  const ingest = [];
  const ingestPort = await pickPort();
  const ingestServer = createHttpServer((req, res) => {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => {
      ingest.push({ url: req.url, origin: req.headers.origin, ua: req.headers["user-agent"], body });
      res.writeHead(202, { "Content-Type": "application/json" });
      res.end('{"accepted":1,"dropped":0}');
    });
  });
  await new Promise((r) => ingestServer.listen(ingestPort, "127.0.0.1", r));
  servers.push(ingestServer);
  const endpoint = `http://127.0.0.1:${ingestPort}/v1/e`;

  const devPort = await pickPort();
  const debugPort = await pickPort();
  const devOrigin = `http://localhost:${devPort}`;
  debugOrigin = `http://127.0.0.1:${debugPort}`;

  const dev = await startRendererDev({ port: devPort, log: path.join(artifactDir, "vite.log") });
  stopRenderer = dev.stop;

  const win = await launchElectron({
    debugPort,
    args: [".", `--user-data-dir=${userDataDir}`],
    env: {
      ...process.env,
      HOME: homeDir,
      NODE_ENV: "development",
      MARKIE_E2E: "1", MARKIE_DEV_URL: devOrigin,
      MARKIE_CRASH_ENDPOINT: endpoint,
    },
    log: path.join(artifactDir, "electron.log"),
  });
  closeWindow = win.close;

  const cdp = await waitFor("CDP", cdpConnect, 40000);
  await cdp.send("Runtime.enable");
  await cdp.send("Page.enable");
  await cdp.send("Page.navigate", { url: devOrigin });
  await waitFor("boot", () => cdp.ev("document.readyState === 'complete'"), 40000);
  await waitFor("first paint", () => cdp.ev(bodyHas("markie")), 40000);

  check("the crash log starts empty", readCrashLogText().trim() === "");

  // ── Errors outside render ──────────────────────────────────────────────
  // Neither of these blanks the window, which is exactly why they used to
  // disappear without a trace.
  await cdp.ev(`window.dispatchEvent(new ErrorEvent("error", {
    error: new Error("probe: window error"), message: "probe: window error" })), true`);
  await cdp.ev(`window.dispatchEvent(new PromiseRejectionEvent("unhandledrejection", {
    promise: Promise.resolve(), reason: new Error("probe: rejected promise") })), true`);
  await new Promise((r) => setTimeout(r, 500));

  const afterGlobals = readCrashLogText();
  check(
    "a thrown error outside render is written down",
    /"source":"window"/.test(afterGlobals) && /window error/.test(afterGlobals),
    afterGlobals.split("\n").slice(-3).join(" | ") || "empty log"
  );
  check(
    "an unhandled promise rejection is written down",
    /"source":"unhandledrejection"/.test(afterGlobals) && /rejected promise/.test(afterGlobals)
  );

  // ── A real render error ────────────────────────────────────────────────
  // This is the one that blanked the window: a component throws during render,
  // React unmounts the tree, and without a boundary the user sees nothing.
  await cdp.ev(`window.dispatchEvent(new Event("markie:crash-probe")), true`);
  await waitFor("crash screen", () => cdp.ev(bodyHas("Markie hit an error")), 10000);

  check("a render error shows a message instead of a blank window", true);
  check(
    "the crash screen says what happened to the user's work",
    await cdp.ev(bodyHas("file on disk is untouched"))
  );
  check("the crash screen offers a way back", await cdp.ev(clickable("Reload")));
  check("the crash screen offers the details", await cdp.ev(bodyHas("Copy details")));
  check(
    "the crash screen says where the crash was recorded",
    await cdp.ev(bodyHas("local crash log"))
  );

  const shot = await cdp.send("Page.captureScreenshot", { format: "png" });
  const { writeFile } = await import("node:fs/promises");
  await writeFile(path.join(artifactDir, "crash-screen.png"), Buffer.from(shot.data, "base64"));

  const afterRender = readCrashLogText();
  const rendered = afterRender
    .split("\n")
    .find((line) => /"source":"react"/.test(line));
  check("the render error reached the crash log", !!rendered);
  check(
    "the report names the component that threw",
    !!rendered && /CrashProbe/.test(rendered),
    rendered?.slice(0, 160) ?? "no react record"
  );
  check("the report carries a stack", !!rendered && /"stack":"/.test(rendered));
  // version/platform live on the sent report (asserted below), not in the
  // local text log: main stamps them when it builds the report.
  check(
    "the crash log holds no document content",
    !/documentContent|"content":/.test(afterRender)
  );

  // ── Reporting ──────────────────────────────────────────────────────────
  // On by default: the crashes above were reported, and each one only once.
  const consent = await cdp.ev(`window.electronAPI.crashConsentGet().then(JSON.stringify)`);
  check("reporting is on by default", JSON.parse(consent).enabled === true, consent);
  await waitFor("the first reports", () => ingest.length > 0, 15000).catch(() => false);
  check("the crashes above reached the endpoint", ingest.length > 0, `${ingest.length} request(s)`);
  const events = () => ingest.flatMap((r) => JSON.parse(r.body).e ?? []);
  check("every request is a Little Friend batch of $error events", events().every((e) => e.n === "$error"));
  check("no request carries an Origin header", ingest.every((r) => r.origin === undefined));
  check("the user agent names the app", ingest.every((r) => /^Markie\/\S+ \(/.test(r.ua ?? "")), ingest[0]?.ua);

  // A crash with the user's real home directory in the message, which is what
  // a filesystem error actually looks like.
  const beforePath = events().length;
  await cdp.ev(`window.dispatchEvent(new ErrorEvent("error", {
    error: new Error("ENOENT: " + ${JSON.stringify(process.env.HOME)} + "/Desktop/Q3 salary review.md"),
    message: "probe with a path" })), true`);
  await waitFor("the path report", () => events().length > beforePath, 10000).catch(() => false);
  const sent = ingest[ingest.length - 1];
  check("it posts to /v1/e", sent?.url === "/v1/e", sent?.url);
  check("the user's home directory never leaves the machine", !sent?.body.includes(process.env.HOME ?? "__no_home__"));
  check("the document's name never leaves the machine", !sent?.body.includes("salary"));
  const event = events().at(-1);
  check("the report names the build", !!event?.p?.rel, `rel=${event?.p?.rel}`);
  check("the report carries frames", typeof event?.p?.stk === "string");
  check("a dev build is marked as test traffic", JSON.parse(sent?.body ?? "{}").d === 1);

  // And turning it off must stop it at once.
  await cdp.ev(`window.electronAPI.crashConsentSet(false)`);
  const afterOff = await cdp.ev(`window.electronAPI.crashConsentGet().then(JSON.stringify)`);
  check("turning reports off persists", JSON.parse(afterOff).enabled === false);
  const before = ingest.length;
  await cdp.ev(`window.dispatchEvent(new ErrorEvent("error", {
    error: new Error("probe: after opting out"), message: "after opting out" })), true`);
  await new Promise((r) => setTimeout(r, 1500));
  check("turning reports off stops the sending", ingest.length === before, `${ingest.length - before} extra`);

  // ── Recovery ───────────────────────────────────────────────────────────
  await cdp.ev(clickReload());
  // Wait for the crash screen to LEAVE, not for the word "markie" to arrive.
  // The crash screen's own heading is "Markie hit an error", so waiting on that
  // word is satisfied by the very screen we are trying to get away from: the
  // wait returned on its first poll and the assertion ran before the reload had
  // painted. The button was fine; the check was measuring nothing.
  // Both halves, and only once the reload has finished loading. Waiting on
  // either one alone measures nothing: "markie" is already on screen because
  // the crash heading contains it, and "no crash heading" is briefly true of
  // the empty body mid-reload. The app is back when the document is complete,
  // something rendered, and the crash screen is gone.
  let recovered = false;
  try {
    await waitFor(
      "the app to come back",
      async () =>
        (await cdp.ev("document.readyState === 'complete'")) &&
        (await cdp.ev(bodyHas("markie"))) &&
        !(await cdp.ev(bodyHas("Markie hit an error"))),
      40000
    );
    recovered = true;
  } catch {
    recovered = false;
  }
  check("reloading from the crash screen brings the app back", recovered);

  cdp.close();
  const failed = checks.filter((c) => !c.passed);
  process.stdout.write(`\n${checks.length - failed.length}/${checks.length} checks passed\n`);
  if (failed.length) process.stdout.write(`failed: ${failed.map((c) => c.name).join(", ")}\n`);
  return failed.length === 0;
}

const clickReload = () => `(() => {
  const b = [...document.querySelectorAll('button')]
    .find((x) => x.textContent.trim() === "Reload");
  if (!b) return false;
  b.click();
  return true;
})()`;

const clickable = (label) => `(() =>
  [...document.querySelectorAll('button')]
    .some((x) => x.textContent.trim() === ${JSON.stringify(label)}))()`;

let ok = false;
try {
  ok = await main();
} catch (err) {
  process.stderr.write(`crash-check failed: ${err.stack ?? err}\n`);
} finally {
  await cleanup();
}
process.exit(ok ? 0 : 1);
