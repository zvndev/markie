// Talks to the running Markie app over its agent bridge (electron/agent-bridge.js).
//
// The MCP server never holds a Cloud session. For anything Cloud it asks the
// app, which syncs with the user's own session and asks the user for consent.
// Electron Markie advertises itself with ~/.markie/agent-bridge-<instance>.json.
// Markie on Apple silicon is the Rust app, which advertises itself in its own
// data folder instead (macAppBridgeDirs). When several builds are running, the
// newest one answers.
import { readdir, readFile, realpath } from "node:fs/promises";
import { connect } from "node:net";
import { join } from "node:path";
import { homedir } from "node:os";
import { spawn } from "node:child_process";

const REPLY_TIMEOUT_MS = 10 * 60 * 1000; // the user may be reading a consent prompt
const LAUNCH_WAIT_MS = 20_000;

function alive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return err && err.code === "EPERM";
  }
}

function newestFirst(a, b) {
  return (Date.parse(b.startedAt) || 0) - (Date.parse(a.startedAt) || 0);
}

/**
 * The newest live bridge advertised in `dir`, or null. With `expect`, only an
 * entry naming that app and that exact socket counts.
 */
export async function findBridge({ dir = join(homedir(), ".markie"), isAlive = alive, expect = null } = {}) {
  let names;
  try {
    names = await readdir(dir);
  } catch {
    return null;
  }
  const found = [];
  for (const name of names) {
    if (!/^agent-bridge-[a-f0-9]+\.json$/.test(name)) continue;
    try {
      const info = JSON.parse(await readFile(join(dir, name), "utf8"));
      const expected = !expect || (info.app === expect.app && info.socket === expect.socket);
      if (typeof info.socket === "string" && typeof info.token === "string" && expected && isAlive(info.pid)) found.push(info);
    } catch {
      // half-written or foreign; skip it
    }
  }
  found.sort(newestFirst);
  return found[0] ?? null;
}

/**
 * Where Markie on Apple silicon advertises its bridge: "Markie App" is the
 * public build's data folder, "Markie Nightly" the super-nightly's
 * (PROFILE_NAME in rust/crates/markie-core/src/paths.rs on rust/markie-rs).
 */
export function macAppBridgeDirs(home = homedir(), platform = process.platform) {
  if (platform !== "darwin") return [];
  return ["Markie App", "Markie Nightly"].map((name) => join(home, "Library", "Application Support", name, "agent"));
}

/**
 * The newest live bridge of any Markie on this computer, or null. Searches
 * `dir` (Electron's ~/.markie when left out) and the Apple silicon app's data
 * folders. The Mac app's bridge is trusted only when it answers as "Markie" on
 * markie-rs.sock inside its own folder, as the Mac app's own MCP adapter
 * requires (rust/crates/markie-agent/mcp/markie-rs-mcp.mjs).
 */
export async function findAnyBridge({ dir, appDirs = macAppBridgeDirs(), isAlive = alive } = {}) {
  const searches = [findBridge({ dir, isAlive })];
  for (const appDir of appDirs) {
    searches.push(realpath(appDir).then(
      (real) => findBridge({ dir: appDir, isAlive, expect: { app: "Markie", socket: join(real, "markie-rs.sock") } }),
      () => null,
    ));
  }
  const found = (await Promise.all(searches)).filter(Boolean);
  found.sort(newestFirst);
  return found[0] ?? null;
}

/** One request, one reply. Rejects with the app's own message on refusal. */
export function callBridge(info, method, params, { timeoutMs = REPLY_TIMEOUT_MS } = {}) {
  return new Promise((resolve, reject) => {
    const socket = connect(info.socket);
    let buf = "";
    const timer = setTimeout(() => {
      socket.destroy();
      reject(new Error("Markie did not answer in time."));
    }, timeoutMs);
    socket.setEncoding("utf8");
    socket.on("connect", () => socket.write(JSON.stringify({ token: info.token, method, params }) + "\n"));
    socket.on("data", (chunk) => {
      buf += chunk;
    });
    socket.on("error", (err) => {
      clearTimeout(timer);
      reject(new Error(err && err.code === "ENOENT" || err && err.code === "ECONNREFUSED" ? "Markie isn't running." : "Markie could not be reached."));
    });
    socket.on("close", () => {
      clearTimeout(timer);
      const line = buf.split("\n")[0];
      let reply;
      try {
        reply = JSON.parse(line);
      } catch {
        reject(new Error("Markie sent an unreadable reply."));
        return;
      }
      if (reply.ok) resolve(reply.result);
      else reject(new Error(reply.error || "Markie refused."));
    });
  });
}

function launchMarkie(platform = process.platform) {
  if (platform !== "darwin") return false;
  try {
    const child = spawn("open", ["-g", "-a", "Markie"], { stdio: "ignore", detached: true });
    child.on("error", () => {});
    child.unref();
    return true;
  } catch {
    return false;
  }
}

/**
 * Tell the app something only if it is already running, and never wait long.
 * For notes the app can use but a write must not depend on: no launch, a
 * short timeout, and null instead of an error.
 */
export async function tellMarkie(method, params, { find = findAnyBridge, call = callBridge, timeoutMs = 2000 } = {}) {
  try {
    const info = await find();
    if (!info) return null;
    return await call(info, method, params, { timeoutMs });
  } catch {
    return null;
  }
}

/** Ask the running app; start it first on macOS when it is not running. */
export async function askMarkie(method, params, {
  find = findAnyBridge,
  call = callBridge,
  launch = launchMarkie,
  waitMs = LAUNCH_WAIT_MS,
  sleep = (ms) => new Promise((r) => setTimeout(r, ms)),
  notRunning = "Markie isn't running. Open the Markie app, sign in to Markie Cloud, and try again.",
} = {}) {
  let info = await find();
  if (!info && launch()) {
    for (let waited = 0; !info && waited < waitMs; waited += 500) {
      await sleep(500);
      info = await find();
    }
  }
  if (!info) throw new Error(notRunning);
  return call(info, method, params);
}
