#!/usr/bin/env node
// The Mac app's MCP adapter runs on the user's own Node, whatever version
// that is. This proves a bundle's adapter starts, and reaches the app's agent
// bridge, on a given Node. In December 2026 the adapter needed Node 22.15
// without saying so, and every agent on an older Node lost Markie with only
// "Connection closed" to go on.
//
//   node rust/scripts/mcp/smoke.mjs <Resources dir> [--node <path>] [--expect-refusal] [--with-old-node]
//
// <Resources dir>   a bundle's Contents/Resources, or a folder laid out by
//                   rust/scripts/stage-mcp.sh
// --node <path>     run the MCP on this Node instead of the one running this
// --expect-refusal  that Node is too old: the MCP must exit with the plain
//                   "needs Node.js 20.6 or later" reason, not crash
// --with-old-node   also run on Node >=20.6 without registerHooks, pinned
//                   by MARKIE_MCP_OLD_NODE or selected from nvm. The
//                   release scripts use this, and fail when there is none.
//
// A fake bridge stands in for the app, in a scratch HOME, with the made-up
// document the calls name. Nothing outside the scratch folder is read or
// written, and the real app is never contacted. CI runs it on several Node
// versions (.github/workflows/ci.yml, job mcp-adapter).
import { fork, spawn, execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { once } from "node:events";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

function fail(message) {
  throw new Error(`mcp smoke: ${message}`);
}

const args = process.argv.slice(2);
const resources = args[0] && !args[0].startsWith("--") ? resolve(args[0]) : fail("usage: smoke.mjs <Resources dir> [--node <path>] [--expect-refusal] [--with-old-node]");
const flag = (name) => args.includes(name);
const nodeAt = args.indexOf("--node");
const node = nodeAt > 0 ? resolve(args[nodeAt + 1] || fail("--node needs a path")) : process.execPath;
const adapter = join(resources, "markie-rs-mcp.mjs");
if (!existsSync(adapter)) fail(`no MCP adapter at ${adapter}`);

function nodeFacts(bin) {
  const out = execFileSync(bin, ["-p", 'JSON.stringify([process.version, typeof require("node:module").registerHooks, typeof require("node:module").register])'], { encoding: "utf8" });
  const [version, hooks, register] = JSON.parse(out);
  return { version, hooks: hooks === "function", register: register === "function" };
}

// A local Node the adapter supports that has no registerHooks: the fallback.
function findOldNode() {
  const candidates = [];
  const pinned = process.env.MARKIE_MCP_OLD_NODE;
  if (pinned) candidates.push(pinned);
  // Oldest first: the closer to the adapter's floor, the more a test there proves.
  const nvm = join(process.env.NVM_DIR || join(homedir(), ".nvm"), "versions", "node");
  const semver = (name) => name.replace(/^v/, "").split(".").map(Number);
  try {
    const names = readdirSync(nvm).filter((name) => /^v\d+\.\d+\.\d+$/.test(name));
    names.sort((a, b) => { const [x, y] = [semver(a), semver(b)]; return x[0] - y[0] || x[1] - y[1] || x[2] - y[2]; });
    if (!pinned) for (const name of names) candidates.push(join(nvm, name, "bin", "node"));
  } catch { /* no nvm */ }
  for (const bin of candidates) {
    try {
      const facts = nodeFacts(bin);
      const [major, minor] = semver(facts.version);
      if ((major > 20 || (major === 20 && minor >= 6)) && !facts.hooks && facts.register) return bin;
    } catch { /* not runnable */ }
  }
  return null;
}

// The entries agents run: the adapter itself (what the Agents panel sets up),
// and in the public layout also the Electron-era path that hands over to it.
const entries = [adapter];
if (existsSync(join(resources, "mcp-server", "markie-mcp.mjs"))) entries.push(join(resources, "mcp", "markie-mcp.mjs"));

const serverDir = entries.length === 2 ? "mcp-server" : "mcp";
const expectedVersion = JSON.parse(readFileSync(join(resources, serverDir, "package.json"), "utf8")).version;
let identity = { appName: "Markie RS", profileName: "Markie RS" };
try {
  const found = JSON.parse(readFileSync(join(resources, "app-identity.json"), "utf8"));
  if (found.appName && found.profileName) identity = found;
} catch { /* the dev build has no identity file */ }

async function run(bin, entry, expectRefusal) {
  // sockaddr_un is short on macOS: keep the scratch home short.
  const home = realpathSync(mkdtempSync("/tmp/mcp-smoke-"));
  try {
    const base = process.platform === "darwin" ? join(home, "Library", "Application Support") : join(home, ".local", "share");
    const agentDir = join(base, identity.profileName, "agent");
    mkdirSync(agentDir, { recursive: true });
    const document = join(home, "Documents", "plan.md");
    mkdirSync(join(home, "Documents"));
    writeFileSync(document, "# A made-up plan\n\nShip the smoke test.\n");

    const env = { PATH: process.env.PATH, HOME: home };
    let bridge;
    async function startBridge() {
      bridge = fork(fileURLToPath(new URL("./smoke-bridge.mjs", import.meta.url)), [agentDir, identity.appName], { execPath: bin, env });
      const [ready] = await Promise.race([once(bridge, "message"), once(bridge, "exit")]);
      if (ready !== "ready") fail("scratch bridge exited before becoming ready");
      return bridge.pid;
    }
    async function stopBridge() {
      if (!bridge?.connected) return;
      const stopped = once(bridge, "exit");
      bridge.disconnect();
      const [code] = await stopped;
      if (code !== 0) fail(`scratch bridge exited with ${code}`);
    }

    const child = spawn(bin, [entry], { env, stdio: ["pipe", "pipe", "pipe"] });
    let stderr = "";
    child.stderr.setEncoding("utf8").on("data", (c) => { stderr += c; });
    const exited = new Promise((ok) => child.on("exit", (code) => ok(code)));
    const timer = setTimeout(() => { child.kill(); }, 30_000);
    try {
      if (expectRefusal) {
        child.stdin.end();
        const code = await exited;
        if (code === 0) fail(`${entry} started on a Node it should refuse`);
        if (!/needs Node\.js 20\.6 or later/.test(stderr)) fail(`${entry} did not give the plain reason. stderr:\n${stderr}`);
        return;
      }

      let out = "";
      const waiting = new Map();
      child.stdout.setEncoding("utf8").on("data", (chunk) => {
        out += chunk;
        let nl;
        while ((nl = out.indexOf("\n")) >= 0) {
          const line = out.slice(0, nl);
          out = out.slice(nl + 1);
          if (!line.trim()) continue;
          const answer = JSON.parse(line);
          waiting.get(answer.id)?.(answer);
        }
      });
      let id = 0;
      const ask = (method, params) => new Promise((ok, no) => {
        const mine = ++id;
        waiting.set(mine, ok);
        exited.then((code) => no(new Error(`the MCP server exited with ${code} before answering ${method}. stderr:\n${stderr}`)));
        child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: mine, method, params }) + "\n");
      });
      const text = (answer) => answer.result?.content?.[0]?.text ?? "";

      const init = await ask("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "mcp-smoke", version: "1" } });
      if (init.result?.serverInfo?.name !== "markie-mcp" || !expectedVersion || init.result.serverInfo.version !== expectedVersion) {
        fail(`unexpected initialize answer: ${JSON.stringify(init)}; expected markie-mcp ${expectedVersion}`);
      }
      const tools = (await ask("tools/list", {})).result?.tools?.map((t) => t.name) ?? [];
      for (const name of ["markie_read_document", "markie_open_in_markie", "markie_cloud_status"]) {
        if (!tools.includes(name)) fail(`${name} is missing from tools/list`);
      }
      const call = (name) => ask("tools/call", { name, arguments: { path: document } });
      async function absent() {
        const status = await call("markie_cloud_status");
        if (!status.result?.isError || !text(status).includes("isn't running")) fail(`missing app not reported: ${JSON.stringify(status)}`);
        const read = await call("markie_read_document");
        if (!text(read).includes("Ship the smoke test.")) fail(`local read failed: ${JSON.stringify(read)}`);
      }
      async function connected(pid) {
        for (const method of ["cloud_status", "open_in_markie"]) {
          const result = JSON.parse(text(await call(`markie_${method}`)));
          if (result.method !== method || result.answeredBy !== identity.appName || result.pid !== pid) {
            fail(`${method} did not reach app PID ${pid}: ${JSON.stringify(result)}`);
          }
        }
      }
      await absent();
      const first = await startBridge();
      await connected(first);
      await stopBridge();
      await absent();
      const second = await startBridge();
      if (first === second) fail("the app process did not change");
      await connected(second);
      child.stdin.end();
      const code = await exited;
      if (code !== 0) fail(`the MCP server exited with ${code}. stderr:\n${stderr}`);
    } finally {
      clearTimeout(timer);
      child.kill();
      await stopBridge();
    }
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
}

const nodes = [node];
if (flag("--with-old-node")) {
  const old = findOldNode();
  if (!old) fail("no supported Node >=20.6 without registerHooks to test with. Install one, for example `nvm install 22.14`, or set MARKIE_MCP_OLD_NODE.");
  nodes.push(old);
}
for (const bin of nodes) {
  const { version } = nodeFacts(bin);
  for (const entry of entries) {
    try {
      await run(bin, entry, flag("--expect-refusal"));
    } catch (err) {
      fail(`${entry.slice(resources.length + 1)} on Node ${version}: ${err.message}`);
    }
    console.log(`mcp smoke: ${entry.slice(resources.length + 1)} ${flag("--expect-refusal") ? "refuses plainly" : "works"} on Node ${version}`);
  }
}
