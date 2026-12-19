// Run the unchanged Node MCP against Markie RS only. Never discover or launch
// Electron. This adapter is retired when the MCP itself is ported to Rust.
// A namespace import, never `import { registerHooks }`: a named import of an
// export this Node lacks fails before any line here runs, and the agent sees
// only "Connection closed". Which loader API is used is decided below.
import * as nodeModule from "node:module";
import { existsSync, readFileSync, realpathSync } from "node:fs";
import { homedir } from "node:os";
import { resolve, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = fileURLToPath(new URL(".", import.meta.url));
// The public Mac app keeps Electron's server in mcp-server/, because its
// mcp/markie-mcp.mjs is the hand-over to this file (rust/scripts/stage-mcp.sh).
// The nightly and the dev build keep it in mcp/.
const bundled = [join(here, "mcp-server", "markie-mcp.mjs"), join(here, "mcp", "markie-mcp.mjs")].find((file) => existsSync(file));
const server = pathToFileURL(resolve(process.env.MARKIE_RS_MCP_SERVER ||
  bundled || join(here, "../../../../mcp/markie-mcp.mjs")));
const client = new URL("./agent-client.mjs", server);
// Which build this adapter belongs to: the name the app answers with, and the
// name of its data folder. The Mac app ("Markie", data in "Markie Nightly" on
// the super-nightly channel, "Markie App" on the public feeds) says so in
// app-identity.json beside this file, written by the bundle script and
// covered by the bundle's signature. Only those exact pairs are honoured;
// anything else is the dev build.
let appName = "Markie RS", profileName = "Markie RS";
try {
  const identity = JSON.parse(readFileSync(join(here, "app-identity.json"), "utf8"));
  if (identity.appName === "Markie" && ["Markie Nightly", "Markie App"].includes(identity.profileName)) ({ appName, profileName } = identity);
} catch { /* The dev build and a source checkout have no such file. */ }
const base = process.platform === "darwin"
  ? join(homedir(), "Library", "Application Support")
  : process.env.XDG_DATA_HOME || join(homedir(), ".local", "share");
const directory = resolve(process.env.MARKIE_RS_DATA_DIR || join(base, profileName), "agent");
let realDirectory;
try { realDirectory = realpathSync(directory); } catch { realDirectory = directory; }

// The edits the adapter makes to Electron's server as Node loads it, by URL.
// Plain data, so they can also be sent to a loader thread.
const patches = [
  [client.href, [
    ['dir = join(homedir(), ".markie")', `dir = ${JSON.stringify(directory)}`],
    ["launch = launchMarkie", "launch = () => false"],
    ["Open the Markie app, sign in to Markie Cloud", `Open ${appName}, sign in to Markie Cloud`],
    // Accept only this app's live listener. Never follow a discovery entry
    // naming another app's socket, including through relative paths.
    ["&& isAlive(info.pid)", `&& info.app === ${JSON.stringify(appName)} && info.socket === ${JSON.stringify(join(realDirectory, "markie-rs.sock"))} && isAlive(info.pid)`],
  ]],
  [server.href, [[
    `const launcher = markieOpenCommand(g.path);
      if (!launcher.ok) throw new Error(launcher.error);
      const child = spawn(launcher.command, launcher.args, {
        stdio: "ignore",
        detached: true,
      });
      child.unref();
      return launcher.message;`,
    `return await askMarkie("open_in_markie", { path: g.path }, {
        notRunning: ${JSON.stringify(`${appName} isn't running. Open ${appName} and try again.`)},
      });`,
  ]]],
];

// Applies one file's edits. Self-contained on purpose: for module.register its
// source text runs in the loader thread.
function patchSource(source, edits) {
  for (const [needle, replacement] of edits) {
    const at = source.indexOf(needle);
    if (at < 0 || source.indexOf(needle, at + needle.length) >= 0) {
      throw new Error("This Node MCP version is not compatible with the Markie RS adapter.");
    }
    source = source.slice(0, at) + replacement + source.slice(at + needle.length);
  }
  return source;
}

// Node runs the user's own install, so this must work on every Node an agent
// may have. Node 22.15 and later patch in this thread (registerHooks). Node
// 20.6 to 22.14, and 18.19 and later 18s, have only module.register, which
// runs the same patch in a loader thread. Anything older gets a plain reason
// on stderr, which agents show, instead of a crash. The CI job mcp-adapter and
// the release scripts run rust/scripts/mcp/smoke.mjs on such a Node.
if (typeof nodeModule.registerHooks === "function") {
  const edits = new Map(patches);
  nodeModule.registerHooks({
    load(url, context, next) {
      const loaded = next(url, context);
      const mine = edits.get(url);
      return mine ? { ...loaded, source: patchSource(Buffer.from(loaded.source).toString("utf8"), mine) } : loaded;
    },
  });
} else if (typeof nodeModule.register === "function") {
  const hooks = `const patchSource = ${patchSource.toString()};
let edits = new Map();
export function initialize(data) { edits = new Map(data); }
export async function load(url, context, next) {
  const loaded = await next(url, context);
  const mine = edits.get(url);
  return mine ? { ...loaded, source: patchSource(Buffer.from(loaded.source).toString("utf8"), mine) } : loaded;
}
`;
  nodeModule.register(`data:text/javascript,${encodeURIComponent(hooks)}`, import.meta.url, { data: patches });
} else {
  process.stderr.write(`${appName}'s MCP server needs Node.js 20.6 or later, and this is Node ${process.version} (${process.execPath}). Install the current LTS from https://nodejs.org, then restart your agent.\n`);
  process.exit(1);
}

await import(server.href);
