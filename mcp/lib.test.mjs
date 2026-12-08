import { test } from "node:test";
import assert from "node:assert/strict";
import {
  guardPath,
  matchQuery,
  classifyAgentFile,
  isCachedAgentPath,
  groupSkills,
  markieOpenCommand,
  AGENT_TOOLS,
  READ_FORMATS,
  WRITE_FORMATS,
  parseFormats,
  readOnlyWriteRefusal,
  checkWritableContent,
  inviteArgs,
} from "./lib.mjs";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, symlinkSync, realpathSync, rmSync, existsSync } from "node:fs";
import { INSTRUCTIONS, applyMarkieFrontMatter } from "./conventions.mjs";
import { MARKDOWN_GUIDE, GUIDE_URI, guideEssentials } from "./markdown-guide.mjs";
import { checkMarkdown } from "./check-md.mjs";
import { checkDarkmown } from "./check-wd.mjs";
import { DARKMOWN_SOURCE_LIMIT } from "./darkmown-limits.mjs";
// The pinned Darkmown compiler the app's preview runs. A test file may reach out
// of mcp/; the server code may not (see the scan.mjs header).
import { compileFromMemory } from "../src/lib/darkmown/vendor/compiler-browser.mjs";
import { walk, scanTargets, DEFAULT_BUDGET } from "./scan.mjs";
import { homedir, tmpdir } from "node:os";
import { spawn } from "node:child_process";
import { dirname as pdirname, join as pjoin, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import { createHash } from "node:crypto";

const HOME = "/home/u";
const MCP_DIR = pdirname(fileURLToPath(import.meta.url));

// The config-folder overrides the developer's own shell may carry
// (CLAUDE_CONFIG_DIR, CODEX_HOME) would add their real skills and documents to
// the scan, so the child never inherits them. A test that sets one itself
// still passes it through; `isolate` drops even those.
const SHELL_CONFIG_DIRS = { CLAUDE_CONFIG_DIR: process.env.CLAUDE_CONFIG_DIR, CODEX_HOME: process.env.CODEX_HOME };
function startMcpClient(home, { isolate = false } = {}) {
  const env = { ...process.env, HOME: home, USERPROFILE: home };
  for (const [name, inherited] of Object.entries(SHELL_CONFIG_DIRS)) {
    if (isolate || env[name] === inherited) delete env[name];
  }
  const child = spawn(process.execPath, [pjoin(MCP_DIR, "markie-mcp.mjs")], {
    cwd: pdirname(MCP_DIR),
    env,
    stdio: ["pipe", "pipe", "pipe"],
  });
  const pending = new Map();
  const stderr = [];
  let buffer = "";
  let id = 1;

  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (chunk) => {
    buffer += chunk;
    const lines = buffer.split("\n");
    buffer = lines.pop() ?? "";
    for (const line of lines) {
      if (!line.trim()) continue;
      const msg = JSON.parse(line);
      const waiter = pending.get(msg.id);
      if (waiter) {
        pending.delete(msg.id);
        waiter.resolve(msg);
      }
    }
  });
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => stderr.push(chunk));
  child.on("exit", () => {
    const err = new Error(`MCP server exited early: ${stderr.join("")}`);
    for (const waiter of pending.values()) waiter.reject(err);
    pending.clear();
  });

  function request(method, params) {
    const reqId = id++;
    const response = new Promise((resolve, reject) => {
      const timeout = setTimeout(() => {
        pending.delete(reqId);
        reject(new Error(`Timed out waiting for ${method}: ${stderr.join("")}`));
      }, 3000);
      pending.set(reqId, {
        resolve: (msg) => {
          clearTimeout(timeout);
          resolve(msg);
        },
        reject: (err) => {
          clearTimeout(timeout);
          reject(err);
        },
      });
    });
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: reqId, method, params }) + "\n");
    return response;
  }

  return {
    request,
    notify(method, params) {
      child.stdin.write(JSON.stringify({ jsonrpc: "2.0", method, params }) + "\n");
    },
    callTool(name, args) {
      return request("tools/call", { name, arguments: args });
    },
    close() {
      child.kill();
    },
  };
}

// These "allow" cases use a REAL temp home because guardPath now canonicalizes
// via realpath (a fake /home/u would be rewritten by macOS autofs resolution).
test("guardPath allows ordinary markdown under home", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  try {
    for (const rel of ["notes.md", "projects/app/README.md", "Desktop/Coding/x.markdown", "a/b/c.mdx"]) {
      const p = pjoin(home, rel);
      const r = guardPath(p, home);
      assert.equal(r.ok, true, `${p} should be allowed: ${r.error}`);
      assert.equal(r.path, p);
    }
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("guardPath expands ~ against home", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  try {
    const r = guardPath("~/notes.md", home);
    assert.equal(r.ok, true);
    assert.equal(r.path, pjoin(home, "notes.md"));
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("guardPath allows the skill/agent allowlist roots despite the dot-dir", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  try {
    for (const rel of [
      ".claude/skills/kirby/SKILL.md",
      ".codex/AGENTS.md",
      ".codex/notes/todo.md",
      ".agents/skills/pdf/SKILL.md",
      ".cursor/skills/pdf/SKILL.md",
      ".gemini/skills/pdf/SKILL.md",
    ]) {
      assert.equal(guardPath(pjoin(home, rel), home).ok, true, `${rel} should be allowed`);
    }
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("guardPath follows a Claude or Codex config folder the user has moved", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const previous = {
    CLAUDE_CONFIG_DIR: process.env.CLAUDE_CONFIG_DIR,
    CODEX_HOME: process.env.CODEX_HOME,
  };
  try {
    // The realistic case: config folders tucked inside ~/.config, which the
    // dot-dir rule prunes unless the allowlist names them.
    process.env.CLAUDE_CONFIG_DIR = pjoin(home, ".config", "claude");
    process.env.CODEX_HOME = pjoin(home, ".config", "codex");
    for (const configured of [process.env.CLAUDE_CONFIG_DIR, process.env.CODEX_HOME]) {
      mkdirSync(pjoin(configured, "skills", "pdf"), { recursive: true });
      const file = pjoin(configured, "skills", "pdf", "SKILL.md");
      assert.equal(guardPath(file, home).ok, true, `${configured} is still readable`);
      assert.equal(
        guardPath(file, home, { mode: "write" }).ok,
        false,
        "and is still no place for an agent to write",
      );
      // Only the skills folder inside it, as for every other tool.
      assert.equal(guardPath(pjoin(configured, "notes.md"), home).ok, false);
    }
  } finally {
    for (const [key, value] of Object.entries(previous)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
    rmSync(home, { recursive: true, force: true });
  }
});

test("guardPath rejects non-markdown files", () => {
  const r = guardPath("/home/u/notes.txt", HOME);
  assert.equal(r.ok, false);
});

test("guardPath rejects paths outside home (incl. traversal)", () => {
  assert.equal(guardPath("/etc/passwd.md", HOME).ok, false);
  assert.equal(guardPath("/home/u/../etc/x.md", HOME).ok, false);
});

test("guardPath rejects excluded segments and hidden dirs", () => {
  for (const p of [
    "/home/u/proj/node_modules/x.md",
    "/home/u/app/tmp/x.md",
    "/home/u/app/temp/x.md",
    "/home/u/.config/x.md",
    "/home/u/.claude/sessions/x.md", // dot-dir, not an allowlist root
  ]) {
    assert.equal(guardPath(p, HOME).ok, false, `${p} should be rejected`);
  }
});

test("guardPath still prunes vendored dirs nested inside an allowlist root", () => {
  assert.equal(
    guardPath("/home/u/.claude/skills/k/node_modules/x.md", HOME).ok,
    false,
  );
});

test("matchQuery matches on name or path, case-insensitive; empty matches all", () => {
  const row = { name: "SKILL.md", path: "/home/u/.claude/skills/Brainstorm/SKILL.md", dir: "" };
  assert.equal(matchQuery(row, "skill"), true);
  assert.equal(matchQuery(row, "BRAINSTORM"), true);
  assert.equal(matchQuery(row, "nope"), false);
  assert.equal(matchQuery(row, ""), true);
});

test("classifyAgentFile mirrors src/lib/agent-files.ts", () => {
  assert.equal(classifyAgentFile("/x/.claude/CLAUDE.md", "CLAUDE.md"), "claude");
  assert.equal(classifyAgentFile("/x/proj/CLAUDE.md", "CLAUDE.md"), "claude");
  assert.equal(classifyAgentFile("/x/.claude/skills/k/SKILL.md", "SKILL.md"), "claude");
  assert.equal(classifyAgentFile("/x/proj/AGENTS.md", "AGENTS.md"), "openai");
  assert.equal(classifyAgentFile("/x/.codex/notes.md", "notes.md"), "openai");
  assert.equal(classifyAgentFile("/x/proj/GEMINI.md", "GEMINI.md"), "gemini");
  assert.equal(classifyAgentFile("/x/proj/.cursorrules", ".cursorrules"), "cursor");
  assert.equal(classifyAgentFile("/x/p/agents.md", "agents.md"), "openai");
  assert.equal(classifyAgentFile("/x/p/README.md", "README.md"), null);
});

test("groupSkills groups classified files by tool, in display order", () => {
  const rows = [
    { name: "README.md", path: "/x/README.md", dir: "/x" },
    { name: "AGENTS.md", path: "/x/.codex/AGENTS.md", dir: "/x/.codex" },
    { name: "CLAUDE.md", path: "/x/CLAUDE.md", dir: "/x" },
    { name: "SKILL.md", path: "/x/.claude/skills/k/SKILL.md", dir: "/x/.claude/skills/k" },
  ];
  const groups = groupSkills(rows);
  // README is not an agent file → excluded; empty groups dropped
  const ids = groups.map((g) => g.id);
  assert.deepEqual(ids, ["claude", "openai"]);
  assert.equal(groups[0].files.length, 2); // CLAUDE.md + SKILL.md
  assert.equal(groups[1].files.length, 1); // AGENTS.md
});

// The index scans five skills folders plus the two a user can move, and the
// classifier knew about two of them: a skill under ~/.agents, ~/.cursor or
// ~/.gemini was scanned and then dropped from markie_list_skills, and one
// under a moved CODEX_HOME had no ".codex" in its path to be recognised by.
test("groupSkills files a skill under every folder the scan reads, by the configured roots", () => {
  const home = "/home/u";
  const env = { CLAUDE_CONFIG_DIR: "/home/u/.config/claude", CODEX_HOME: "/home/u/.config/codex" };
  const rows = [
    { name: "SKILL.md", path: "/home/u/.config/claude/skills/a/SKILL.md", dir: "/home/u/.config/claude/skills/a" },
    { name: "SKILL.md", path: "/home/u/.config/codex/skills/b/SKILL.md", dir: "/home/u/.config/codex/skills/b" },
    { name: "SKILL.md", path: "/home/u/.cursor/skills/c/SKILL.md", dir: "/home/u/.cursor/skills/c" },
    { name: "SKILL.md", path: "/home/u/.gemini/skills/d/SKILL.md", dir: "/home/u/.gemini/skills/d" },
    { name: "SKILL.md", path: "/home/u/.agents/skills/e/SKILL.md", dir: "/home/u/.agents/skills/e" },
    { name: "README.md", path: "/home/u/notes/README.md", dir: "/home/u/notes" },
  ];
  const groups = groupSkills(rows, { home, env });
  const byId = Object.fromEntries(groups.map((g) => [g.id, g.files.map((f) => f.path)]));
  assert.deepEqual(byId.claude, ["/home/u/.config/claude/skills/a/SKILL.md"]);
  assert.deepEqual(byId.openai, ["/home/u/.config/codex/skills/b/SKILL.md"]);
  assert.deepEqual(byId.cursor, ["/home/u/.cursor/skills/c/SKILL.md"]);
  assert.deepEqual(byId.gemini, ["/home/u/.gemini/skills/d/SKILL.md"]);
  assert.deepEqual(byId.universal, ["/home/u/.agents/skills/e/SKILL.md"]);
  assert.deepEqual(groups.map((g) => g.id), ["claude", "openai", "gemini", "cursor", "universal"]);
  assert.ok(AGENT_TOOLS.some((t) => t.id === "universal" && t.label === "Universal"));
});

// A home for a test that lists what a scan classifies. The classifier refuses
// agent files under a cache segment, and a Linux runner's temp root is /tmp,
// which is one: a home there lists nothing. Such a home goes beside the real
// home folder instead.
function classifiableHome(prefix) {
  const base = isCachedAgentPath(tmpdir() + sep) ? homedir() : tmpdir();
  return realpathSync(mkdtempSync(pjoin(base, prefix)));
}

test("a scan of a home with every skills folder lists every skill, moved Codex home included", async () => {
  const home = classifiableHome("markie-skillscan-");
  const previous = process.env.CODEX_HOME;
  try {
    process.env.CODEX_HOME = pjoin(home, ".config", "codex");
    const folders = {
      ".claude": "claude",
      ".codex": "openai",
      ".cursor": "cursor",
      ".gemini": "gemini",
      ".agents": "universal",
      ".config/codex": "openai",
    };
    for (const folder of Object.keys(folders)) {
      const dir = pjoin(home, folder, "skills", folder.replace(/[./]/g, "") + "-skill");
      mkdirSync(dir, { recursive: true });
      writeFileSync(pjoin(dir, "SKILL.md"), "---\nname: x\ndescription: y\n---\n");
    }
    const rows = await walk(home, { home });
    const skills = rows.filter((r) => r.name === "SKILL.md");
    assert.equal(skills.length, 6, "the scan reaches every folder");
    const groups = groupSkills(rows, { home, env: process.env });
    const listed = groups.flatMap((g) => g.files.map((f) => [g.id, f.path]));
    assert.equal(listed.length, 6, "and every skill is grouped");
    for (const [folder, tool] of Object.entries(folders)) {
      const hit = listed.find(([, p]) => p.startsWith(pjoin(home, folder, "skills") + "/"));
      assert.ok(hit, `${folder} is listed`);
      assert.equal(hit[0], tool, `${folder} lands under ${tool}`);
    }
  } finally {
    if (previous === undefined) delete process.env.CODEX_HOME;
    else process.env.CODEX_HOME = previous;
    rmSync(home, { recursive: true, force: true });
  }
});

// A configured Codex or Claude home outside the user's home is allowlisted,
// but a scan that starts at home never reaches it.
test("scanTargets starts at home and at each configured skills folder outside it", () => {
  const home = "/home/u";
  assert.deepEqual(scanTargets(home, {}), [home]);
  assert.deepEqual(
    scanTargets(home, { CODEX_HOME: "/home/u/.config/codex", CLAUDE_CONFIG_DIR: "/home/u/.claude" }),
    [home],
  );
  assert.deepEqual(
    scanTargets(home, { CODEX_HOME: "/opt/codex", CLAUDE_CONFIG_DIR: "/srv/claude" }),
    [home, "/srv/claude/skills", "/opt/codex/skills"],
  );
});

test("markie_list_skills lists a skill under a CODEX_HOME outside the home folder", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const codexHome = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-codex-")));
  const previous = process.env.CODEX_HOME;
  process.env.CODEX_HOME = codexHome;
  const client = startMcpClient(home);
  try {
    mkdirSync(pjoin(codexHome, "skills", "pdf"), { recursive: true });
    writeFileSync(pjoin(codexHome, "skills", "pdf", "SKILL.md"), "---\nname: pdf\ndescription: y\n---\n");
    mkdirSync(pjoin(home, ".claude", "skills", "mine"), { recursive: true });
    writeFileSync(pjoin(home, ".claude", "skills", "mine", "SKILL.md"), "---\nname: mine\ndescription: y\n---\n");
    await client.request("initialize", {
      protocolVersion: "2024-11-05",
      capabilities: {},
      clientInfo: { name: "markie-test", version: "0.0.0" },
    });
    const res = await client.callTool("markie_list_skills", {});
    const groups = JSON.parse(res.result.content[0].text);
    const codex = groups.find((g) => g.tool === "OpenAI · Codex");
    assert.ok(codex, "the Codex group is listed");
    assert.deepEqual(codex.files.map((f) => f.path), [pjoin(codexHome, "skills", "pdf", "SKILL.md")]);
    const claude = groups.find((g) => g.tool === "Claude");
    assert.deepEqual(claude.files.map((f) => f.path), [pjoin(home, ".claude", "skills", "mine", "SKILL.md")]);
  } finally {
    client.close();
    if (previous === undefined) delete process.env.CODEX_HOME;
    else process.env.CODEX_HOME = previous;
    rmSync(home, { recursive: true, force: true });
    rmSync(codexHome, { recursive: true, force: true });
  }
});

// What the scan lists it can also read: a configured skills folder outside
// home is a start point of the scan, so the guard has to accept a path under
// it, read-only as every skills folder is.
test("guardPath reads a SKILL.md under a configured skills folder outside home, and nothing beside it", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const codexHome = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-codex-")));
  const previous = process.env.CODEX_HOME;
  process.env.CODEX_HOME = codexHome;
  try {
    mkdirSync(pjoin(codexHome, "skills", "pdf", "node_modules"), { recursive: true });
    mkdirSync(pjoin(codexHome, "sessions"), { recursive: true });
    const skill = pjoin(codexHome, "skills", "pdf", "SKILL.md");
    writeFileSync(skill, "---\nname: pdf\ndescription: y\n---\n");
    writeFileSync(pjoin(codexHome, "sessions", "notes.md"), "x");
    const read = guardPath(skill, home);
    assert.equal(read.ok, true, read.error);
    assert.equal(read.path, skill);
    const write = guardPath(skill, home, { mode: "write" });
    assert.equal(write.ok, false);
    assert.match(write.error, /disabled/);
    assert.equal(guardPath(pjoin(codexHome, "sessions", "notes.md"), home).ok, false, "only the skills folder");
    assert.equal(guardPath(pjoin(codexHome, "skills", "pdf", "node_modules", "x.md"), home).ok, false);
    assert.equal(guardPath(pjoin(codexHome, "skills", "new.md"), home, { mode: "write" }).ok, false);
  } finally {
    if (previous === undefined) delete process.env.CODEX_HOME;
    else process.env.CODEX_HOME = previous;
    rmSync(home, { recursive: true, force: true });
    rmSync(codexHome, { recursive: true, force: true });
  }
});

test("the server reads and checks a skill it lists under an outside CODEX_HOME, and will not write there", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const codexHome = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-codex-")));
  const previous = process.env.CODEX_HOME;
  process.env.CODEX_HOME = codexHome;
  const client = startMcpClient(home);
  try {
    const skill = pjoin(codexHome, "skills", "pdf", "SKILL.md");
    mkdirSync(pjoin(codexHome, "skills", "pdf"), { recursive: true });
    writeFileSync(skill, "---\nname: pdf\ndescription: y\n---\n# pdf\n");
    await client.request("initialize", {
      protocolVersion: "2024-11-05",
      capabilities: {},
      clientInfo: { name: "markie-test", version: "0.0.0" },
    });
    const listed = await client.callTool("markie_list_skills", {});
    const paths = JSON.parse(listed.result.content[0].text).flatMap((g) => g.files.map((f) => f.path));
    assert.ok(paths.includes(skill), "the scan lists it");
    const read = await client.callTool("markie_read_md", { path: skill });
    assert.equal(read.result.isError, undefined, read.result.content[0].text);
    assert.match(read.result.content[0].text, /# pdf/);
    const checked = await client.callTool("markie_check_md", { path: skill });
    assert.equal(checked.result.isError, undefined, checked.result.content[0].text);
    assert.equal(JSON.parse(checked.result.content[0].text).ok, true);
    const wrote = await client.callTool("markie_write_md", { path: skill, content: "# replaced\n" });
    assert.equal(wrote.result.isError, true, "a write there is refused");
    assert.match(wrote.result.content[0].text, /writing agent\/skill files is disabled/);
    assert.match(readFileSync(skill, "utf8"), /# pdf/);
  } finally {
    client.close();
    if (previous === undefined) delete process.env.CODEX_HOME;
    else process.env.CODEX_HOME = previous;
    rmSync(home, { recursive: true, force: true });
    rmSync(codexHome, { recursive: true, force: true });
  }
});

test("markieOpenCommand uses the Markie app on macOS", () => {
  assert.deepEqual(markieOpenCommand("/Users/u/Notes/a.md", "darwin"), {
    ok: true,
    command: "open",
    args: ["-a", "Markie", "/Users/u/Notes/a.md"],
    message: "Opening /Users/u/Notes/a.md in Markie",
  });
});

test("markieOpenCommand launches the installed Markie executable on Windows", () => {
  const exe = "C:\\Users\\u\\AppData\\Local\\Programs\\Markie\\Markie.exe";
  assert.deepEqual(
    markieOpenCommand("C:\\Users\\u\\Notes\\a.md", "win32", {
      env: { LOCALAPPDATA: "C:\\Users\\u\\AppData\\Local" },
      exists: (p) => p === exe,
    }),
    {
      ok: true,
      command: exe,
      args: ["C:\\Users\\u\\Notes\\a.md"],
      message: "Opening C:\\Users\\u\\Notes\\a.md in Markie",
    }
  );
});

test("markieOpenCommand falls back to explorer.exe, never a shell", () => {
  // The old powershell -Command form appended the path to the script text
  // instead of binding it, so nothing opened at all. `cmd.exe /c start` was
  // rejected because a filename containing `&` would be executed by cmd.
  assert.deepEqual(
    markieOpenCommand("C:\\Users\\u\\Notes\\a&calc&.md", "win32", {
      env: { SystemRoot: "C:\\Windows" },
      exists: () => false,
    }),
    {
      ok: true,
      command: "C:\\Windows\\explorer.exe",
      args: ["C:\\Users\\u\\Notes\\a&calc&.md"],
      message: "Opening C:\\Users\\u\\Notes\\a&calc&.md with your system's default app for that file",
    }
  );
});

test("markieOpenCommand uses xdg-open on Linux", () => {
  assert.deepEqual(markieOpenCommand("/home/u/Notes/a.md", "linux"), {
    ok: true,
    command: "xdg-open",
    args: ["/home/u/Notes/a.md"],
    message: "Opening /home/u/Notes/a.md with your system's default app for that file",
  });
});

test("markieOpenCommand rejects unsupported platforms", () => {
  const out = markieOpenCommand("/home/u/Notes/a.md", "freebsd");
  assert.equal(out.ok, false);
  assert.match(out.error, /unsupported platform/);
});

test("guardPath denies a .md symlink that points outside home (read escape)", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const outside = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-out-")));
  try {
    writeFileSync(pjoin(outside, "secret.txt"), "TOP SECRET");
    symlinkSync(pjoin(outside, "secret.txt"), pjoin(home, "link.md"));
    const r = guardPath(pjoin(home, "link.md"), home);
    assert.equal(r.ok, false, "symlink to outside-home non-md must be denied");
  } finally {
    rmSync(home, { recursive: true, force: true });
    rmSync(outside, { recursive: true, force: true });
  }
});

test("guardPath denies writing through a symlinked directory (write escape)", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const outside = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-out-")));
  try {
    symlinkSync(outside, pjoin(home, "escape")); // dir symlink under home
    const r = guardPath(pjoin(home, "escape", "implanted.md"), home, { mode: "write" });
    assert.equal(r.ok, false, "write through a symlinked dir must be denied");
  } finally {
    rmSync(home, { recursive: true, force: true });
    rmSync(outside, { recursive: true, force: true });
  }
});

// The two symlink tests above both point at something that already exists, so
// realpath resolves them. A link whose target does NOT exist yet fails realpath
// with ENOENT, which used to read as "an ordinary new file inside home" and let
// a write land anywhere, under any extension. A cloned repo can carry one.
test("guardPath denies a DANGLING symlink that points outside home", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const outside = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-out-")));
  try {
    const target = pjoin(outside, "not-created-yet.plist");
    symlinkSync(target, pjoin(home, "notes.md"));
    assert.equal(existsSync(target), false, "target must not exist for this test");

    const w = guardPath(pjoin(home, "notes.md"), home, { mode: "write" });
    assert.equal(w.ok, false, "write through a dangling escape link must be denied");

    const r = guardPath(pjoin(home, "notes.md"), home);
    assert.equal(r.ok, false, "read through a dangling escape link must be denied");
  } finally {
    rmSync(home, { recursive: true, force: true });
    rmSync(outside, { recursive: true, force: true });
  }
});

test("guardPath resolves a dangling symlink that stays inside home", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  try {
    mkdirSync(pjoin(home, "notes"));
    symlinkSync(pjoin(home, "notes", "real.md"), pjoin(home, "alias.md"));
    const r = guardPath(pjoin(home, "alias.md"), home, { mode: "write" });
    assert.equal(r.ok, true, "an in-home dangling link is legitimate");
    assert.equal(r.path, pjoin(home, "notes", "real.md"), "it resolves to its target");
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("guardPath survives a cycle of dangling symlinks", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  try {
    symlinkSync(pjoin(home, "b.md"), pjoin(home, "a.md"));
    symlinkSync(pjoin(home, "a.md"), pjoin(home, "b.md"));
    const r = guardPath(pjoin(home, "a.md"), home);
    assert.equal(r.ok, false, "a link cycle must be refused, not hang");
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("guardPath allows an ordinary real .md under a real home", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  try {
    mkdirSync(pjoin(home, "notes"));
    writeFileSync(pjoin(home, "notes", "a.md"), "# hi");
    const r = guardPath(pjoin(home, "notes", "a.md"), home);
    assert.equal(r.ok, true, r.error);
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("guardPath write-mode denies the allowlist skill roots (no agent-file implant)", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  try {
    for (const tool of [".claude", ".agents", ".cursor", ".gemini"]) {
      mkdirSync(pjoin(home, tool, "skills"), { recursive: true });
      const file = pjoin(home, tool, "skills", "x.md");
      assert.equal(
        guardPath(file, home, { mode: "write" }).ok,
        false,
        `writing under ~/${tool}/skills must be denied`,
      );
      // but reading is still fine
      assert.equal(guardPath(file, home).ok, true);
    }
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("MCP stdio write/read keeps markdown writes fenced to safe home paths", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const outside = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-out-")));
  const client = startMcpClient(home);
  try {
    await client.request("initialize", {
      protocolVersion: "2024-11-05",
      capabilities: {},
      clientInfo: { name: "markie-test", version: "0.0.0" },
    });
    client.notify("notifications/initialized", {});

    const target = pjoin(home, "workspace", "agent-note.md");
    const body = "# MCP write\n\nLocal fenced markdown.";
    const write = await client.callTool("markie_write_md", { path: target, content: body });
    assert.equal(write.result.isError, undefined);
    assert.match(write.result.content[0].text, /^Wrote \d+ bytes to /);

    const read = await client.callTool("markie_read_md", { path: target });
    assert.equal(read.result.isError, undefined);
    assert.equal(read.result.content[0].text, body);

    const unsafeExtension = await client.callTool("markie_write_md", {
      path: pjoin(home, "workspace", "agent-note.txt"),
      content: "not markdown",
    });
    assert.equal(unsafeExtension.result.isError, true);
    assert.match(unsafeExtension.result.content[0].text, /only \.md, \.markdown, or \.mdx files are allowed/);

    symlinkSync(outside, pjoin(home, "escape"));
    const symlinkEscape = await client.callTool("markie_write_md", {
      path: pjoin(home, "escape", "implanted.md"),
      content: "# escape",
    });
    assert.equal(symlinkEscape.result.isError, true);
    assert.match(symlinkEscape.result.content[0].text, /path must be inside your home folder/);
  } finally {
    client.close();
    rmSync(home, { recursive: true, force: true });
    rmSync(outside, { recursive: true, force: true });
  }
});

// mcp/scan.mjs is a deliberate copy of electron/mdindex.js's exclusion rules:
// the MCP server ships as an extraResource and must never reach into the app's
// asar. A copy only stays correct if something notices when the original moves.
test("scan.mjs exclusion rules and budget stay in sync with electron/mdindex.js", async () => {
  const { EXCLUDED_NAMES, BUNDLE_RE, DEFAULT_BUDGET } = await import("./scan.mjs");
  const { createRequire } = await import("node:module");
  const mdindex = createRequire(import.meta.url)("../electron/mdindex.js");

  assert.deepEqual(
    [...EXCLUDED_NAMES].sort(),
    [...mdindex.EXCLUDED_NAMES].sort(),
    "EXCLUDED_NAMES drifted; copy the list from electron/mdindex.js"
  );
  assert.equal(BUNDLE_RE.source, mdindex.BUNDLE_RE.source, "BUNDLE_RE drifted");
  assert.equal(BUNDLE_RE.flags, mdindex.BUNDLE_RE.flags, "BUNDLE_RE flags drifted");
  assert.deepEqual(
    DEFAULT_BUDGET,
    mdindex.DEFAULT_BUDGET,
    "the scan budget drifted; copy it from electron/mdindex.js"
  );
});

// ---- Agent-facing conventions (initialize instructions + the write path) ----

test("INSTRUCTIONS teach the organization conventions", () => {
  assert.ok(INSTRUCTIONS.length > 200);
  assert.match(INSTRUCTIONS, /markie_find_md/);
  assert.match(INSTRUCTIONS, /project/);
  assert.match(INSTRUCTIONS, /block/);
  assert.match(INSTRUCTIONS, /front matter/i);
});

test("INSTRUCTIONS stay client-agnostic and never recommend date-named blocks", () => {
  // Codex and any other MCP client read this same string, so nothing in it may
  // assume Claude Code.
  assert.doesNotMatch(INSTRUCTIONS, /claude code/i);
  assert.doesNotMatch(INSTRUCTIONS, /codex/i);
  // Phase 3B strips leading date stamps out of derived block names; the
  // instructions must not recommend what the engine deliberately undoes.
  assert.match(INSTRUCTIONS, /never after a date/i);
  // No em-dashes in prose the user reads.
  assert.doesNotMatch(INSTRUCTIONS, /—/);
});

test("applyMarkieFrontMatter adds front matter to a bare document", () => {
  const out = applyMarkieFrontMatter("# Doc\n", { project: "App", block: "auth" });
  assert.equal(
    out,
    "---\nmarkie:\n  project: App\n  block: auth\n---\n# Doc\n"
  );
});

test("applyMarkieFrontMatter merges into existing front matter, preserving other keys", () => {
  const src = "---\ntitle: T\nmarkie:\n  project: Old\n---\nbody\n";
  const out = applyMarkieFrontMatter(src, { project: "New", block: "b" });
  assert.match(out, /title: T/);
  assert.match(out, /project: New/);
  assert.match(out, /block: b/);
  assert.doesNotMatch(out, /project: Old/);
  assert.match(out, /^---\n/);
});

test("applyMarkieFrontMatter quotes values that need it and skips empties", () => {
  const out = applyMarkieFrontMatter("x\n", { project: "My: App", block: null });
  assert.match(out, /project: "My: App"/);
  assert.doesNotMatch(out, /block:/);
});

test("applyMarkieFrontMatter leaves a hyphenated block name unquoted", () => {
  // Every block name the instructions and the skill recommend is hyphenated
  // ("auth-flow", "checkout-redesign"). Quoting them would make the front
  // matter agents produce look nothing like the front matter we show them.
  const out = applyMarkieFrontMatter("x\n", { project: "markie", block: "auth-flow" });
  assert.match(out, /^ {2}block: auth-flow$/m);
});

test("applyMarkieFrontMatter with no declaration returns the content untouched", () => {
  // The parameters are additive: every existing call must produce the exact
  // bytes it always did.
  const src = "---\ntitle: T\n---\n# Doc\n";
  assert.equal(applyMarkieFrontMatter(src, {}), src);
  assert.equal(applyMarkieFrontMatter(src), src);
  assert.equal(applyMarkieFrontMatter(src, { project: null, block: null }), src);
});

test("the write path emits the exact shape the app's extractor reads", () => {
  const out = applyMarkieFrontMatter("# Plan\n", { project: "Markie", block: "organized-workspace" });
  assert.equal(
    out,
    "---\nmarkie:\n  project: Markie\n  block: organized-workspace\n---\n# Plan\n"
  );
});

test("MCP initialize hands the client the conventions, and a declared write lands them on disk", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const client = startMcpClient(home);
  try {
    const init = await client.request("initialize", {
      protocolVersion: "2024-11-05",
      capabilities: {},
      clientInfo: { name: "markie-test", version: "0.0.0" },
    });
    assert.equal(init.result.instructions, INSTRUCTIONS);
    client.notify("notifications/initialized", {});

    // The tool contract is additive: project/block are optional, path/content
    // are still the only required arguments.
    const tools = await client.request("tools/list");
    const write = tools.result.tools.find((t) => t.name === "markie_write_md");
    assert.deepEqual(write.inputSchema.required, ["path", "content"]);
    assert.equal(write.inputSchema.properties.project.type, "string");
    assert.equal(write.inputSchema.properties.block.type, "string");

    const target = pjoin(home, "notes", "plan.md");
    const res = await client.callTool("markie_write_md", {
      path: target,
      content: "# Plan\n",
      project: "Markie",
      block: "organized-workspace",
    });
    assert.equal(res.result.isError, undefined);
    assert.equal(
      readFileSync(target, "utf8"),
      "---\nmarkie:\n  project: Markie\n  block: organized-workspace\n---\n# Plan\n"
    );
  } finally {
    client.close();
    rmSync(home, { recursive: true, force: true });
  }
});

test("markie_list_skills classification hides plugin-cache noise like the app does", () => {
  // The bug: a skill cloned into ~/.codex/plugins/cache showed in MCP results
  // while the app's Skills panel hid it. On this machine that was 1,732 of the
  // 2,284 files markie_list_skills returned.
  assert.equal(
    classifyAgentFile("/home/u/.claude/plugins/cache/foo/SKILL.md", "SKILL.md"),
    null
  );
  assert.equal(
    classifyAgentFile("/home/u/.codex/plugins/cache/foo/SKILL.md", "SKILL.md"),
    null
  );
  assert.equal(
    classifyAgentFile("/home/u/.claude/skills/mine/SKILL.md", "SKILL.md"),
    "claude"
  );
});

test("classification normalizes Windows separators before matching", () => {
  // The app's copy replaced backslashes; the MCP copy did not, so a Windows
  // cache path escaped the filter on one side only.
  assert.equal(
    classifyAgentFile("C:\\Users\\u\\.codex\\plugins\\cache\\f\\SKILL.md", "SKILL.md"),
    null
  );
  assert.equal(classifyAgentFile("C:\\Users\\u\\.codex\\notes.md", "notes.md"), "openai");
});

test("isCachedAgentPath is exported from the MCP surface", () => {
  assert.equal(isCachedAgentPath("/h/.codex/plugins/cache/x/SKILL.md"), true);
  assert.equal(isCachedAgentPath("/h/.codex/skills/x/SKILL.md"), false);
});

// The MCP server ships as an extraResource, OUTSIDE the app's asar. An import
// that reaches up into ../electron or ../src resolves fine in the repo and is
// simply absent in the packaged app (that broke the app once; see the scan.mjs
// header). Tests may reach out, because tests are not packaged; runtime code
// may not. Globbing the directory rather than naming files keeps this honest
// when someone adds a module.
test("no runtime module in mcp/ imports anything outside mcp/", async () => {
  const { readdirSync, readFileSync: readSrc } = await import("node:fs");
  const runtime = readdirSync(MCP_DIR).filter(
    (f) => f.endsWith(".mjs") && !f.endsWith(".test.mjs")
  );
  assert.ok(runtime.length >= 4, `expected the mcp/ runtime modules, saw ${runtime}`);
  for (const file of runtime) {
    const src = readSrc(pjoin(MCP_DIR, file), "utf8");
    const specifiers = [
      ...src.matchAll(/(?:^|\n)\s*(?:import|export)[^;\n]*?from\s+["']([^"']+)["']/g),
      ...src.matchAll(/\bimport\(\s*["']([^"']+)["']\s*\)/g),
      ...src.matchAll(/\brequire\(\s*["']([^"']+)["']\s*\)/g),
    ].map((m) => m[1]);
    for (const spec of specifiers) {
      const local = spec.startsWith("node:") || /^\.\/[^/]+$/.test(spec);
      assert.ok(local, `${file} imports "${spec}", which escapes mcp/`);
    }
  }
});

// ---- Scan budget (markie_find_md walks $HOME on first call) ----

test("walk stops at maxFiles and reports truncation", async () => {
  const root = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-scanbudget-")));
  try {
    for (let i = 0; i < 10; i++) writeFileSync(pjoin(root, `f${i}.md`), "x");
    const stats = {};
    const rows = await walk(root, { home: root, budget: { maxFiles: 3 }, stats });
    assert.equal(rows.length, 3);
    assert.equal(stats.truncated, true);
    assert.equal(stats.reason, "files");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("walk stops descending past maxDepth", async () => {
  const root = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-scandepth-")));
  try {
    let dir = root;
    for (let i = 0; i < 5; i++) {
      dir = pjoin(dir, `d${i}`);
      mkdirSync(dir);
      writeFileSync(pjoin(dir, `f${i}.md`), "x");
    }
    const stats = {};
    const rows = await walk(root, { home: root, budget: { maxDepth: 2 }, stats });
    assert.equal(rows.length, 2);
    assert.equal(stats.truncated, true);
    assert.equal(stats.reason, "depth");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("walk stops when the clock budget is spent", async () => {
  const root = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-scantime-")));
  try {
    mkdirSync(pjoin(root, "a"));
    mkdirSync(pjoin(root, "a", "b"));
    writeFileSync(pjoin(root, "top.md"), "x");
    writeFileSync(pjoin(root, "a", "mid.md"), "x");
    writeFileSync(pjoin(root, "a", "b", "deep.md"), "x");
    // A clock that jumps past the budget after the first directory.
    let ticks = 0;
    const now = () => (ticks++ === 0 ? 0 : 999_999);
    const stats = {};
    const rows = await walk(root, { home: root, budget: { maxMs: 10 }, now, stats });
    assert.equal(rows.map((r) => r.name).join(","), "top.md");
    assert.equal(stats.truncated, true);
    assert.equal(stats.reason, "time");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("an unbudgeted walk reports that it finished", async () => {
  const root = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-scanfull-")));
  try {
    writeFileSync(pjoin(root, "a.md"), "x");
    mkdirSync(pjoin(root, "sub"));
    writeFileSync(pjoin(root, "sub", "b.md"), "x");
    const stats = {};
    const rows = await walk(root, { home: root, stats });
    assert.equal(rows.length, 2);
    assert.equal(stats.truncated, false);
    assert.equal(stats.reason, null);
    assert.equal(stats.dirs, 2);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("markie_find_md says so when the real scan hits its depth cap", async () => {
  // A cap that returns half the disk without saying so is worse than a slow
  // scan: the agent concludes the document does not exist and writes a
  // duplicate, which is exactly what the instructions tell it to avoid.
  // No env override here: the fixture is genuinely deeper than DEFAULT_BUDGET
  // allows, so this exercises the shipped defaults through the shipped server.
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const client = startMcpClient(home);
  try {
    writeFileSync(pjoin(home, "shallow.md"), "x");
    let dir = home;
    for (let i = 0; i <= DEFAULT_BUDGET.maxDepth; i++) {
      dir = pjoin(dir, `d${i}`);
      mkdirSync(dir);
    }
    writeFileSync(pjoin(dir, "too-deep.md"), "x");
    await client.request("initialize", {
      protocolVersion: "2024-11-05",
      capabilities: {},
      clientInfo: { name: "markie-test", version: "0.0.0" },
    });
    const res = await client.callTool("markie_find_md", {});
    const payload = JSON.parse(res.result.content[0].text);
    assert.deepEqual(payload.files.map((f) => f.name), ["shallow.md"]);
    assert.match(payload.truncated, /stopped early \(limit: depth\)/);
  } finally {
    client.close();
    rmSync(home, { recursive: true, force: true });
  }
});

test("a complete scan says nothing about truncation", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const client = startMcpClient(home);
  try {
    writeFileSync(pjoin(home, "a.md"), "x");
    await client.request("initialize", {
      protocolVersion: "2024-11-05",
      capabilities: {},
      clientInfo: { name: "markie-test", version: "0.0.0" },
    });
    const res = await client.callTool("markie_find_md", {});
    const payload = JSON.parse(res.result.content[0].text);
    assert.equal(payload.count, 1);
    assert.equal(payload.truncated, undefined);
  } finally {
    client.close();
    rmSync(home, { recursive: true, force: true });
  }
});

// ---- What Markie renders (the guide, and the static check that enforces it) ----

test("the guide states the rules an agent gets wrong, in one place", () => {
  // Extension lists, because "which extensions" is exactly the question an
  // agent cannot answer from the markdown spec.
  for (const ext of [".png", ".gif", ".svg", ".mp4", ".mov", ".mp3", ".opus"]) {
    assert.ok(MARKDOWN_GUIDE.includes(ext), `guide never mentions ${ext}`);
  }
  // The trap: a picture written to a temp folder displays nothing, silently.
  assert.match(MARKDOWN_GUIDE, /\/tmp/);
  assert.match(MARKDOWN_GUIDE, /<mark>/);
  assert.match(MARKDOWN_GUIDE, /font-size/);
  assert.match(MARKDOWN_GUIDE, /data:image\/png;base64/);
  assert.match(MARKDOWN_GUIDE, /footnote/i);
  assert.match(MARKDOWN_GUIDE, /markie_check_md/);
  // The three shapes an agent cannot invent: a width, an alignment, a video.
  assert.match(MARKDOWN_GUIDE, /<img src="demo\/shot\.png" alt="the dashboard" width="240">/);
  assert.match(MARKDOWN_GUIDE, /<p style="text-align: center;">/);
  assert.match(MARKDOWN_GUIDE, /youtu\.be/);
  // And the one thing that is true of nothing else: dropped in both places.
  assert.match(MARKDOWN_GUIDE, /renders nowhere/i);
});

// Exports parse and sanitize the document's own HTML (src/lib/markdown-html.ts
// runs remark-rehype with allowDangerousHtml, then rehype-raw). The guide said
// the opposite before that landed, which is the kind of claim that has to be
// re-measured rather than re-read.
test("the guide does not claim raw HTML is lost in an export", () => {
  assert.doesNotMatch(MARKDOWN_GUIDE, /No raw HTML survives/i);
  assert.match(MARKDOWN_GUIDE, /Exports, PDFs and shared pages\s+render it/);
});

test("the guide stays client-agnostic prose, like the instructions it folds into", () => {
  assert.doesNotMatch(MARKDOWN_GUIDE, /claude code/i);
  assert.doesNotMatch(MARKDOWN_GUIDE, /codex/i);
  assert.doesNotMatch(MARKDOWN_GUIDE, /—/);
});

test("the short version is a slice of the guide, and reaches the handshake", () => {
  const essentials = guideEssentials();
  assert.ok(essentials.length > 200);
  assert.ok(MARKDOWN_GUIDE.includes(essentials), "the digest is not part of the guide");
  // No second copy: the instructions interpolate the same slice.
  assert.ok(INSTRUCTIONS.includes(essentials), "the handshake lost the short version");
  assert.match(INSTRUCTIONS, /markie_check_md/);
  assert.match(INSTRUCTIONS, /markie_guide/);
});

// SKILL.md is the short, decisive copy an agent reads without calling a tool. It
// no longer embeds the guide: it makes the same decisions in a screen and sends
// the agent to markie_guide for the examples. What it must not do is drift into
// teaching something the guide (and the renderer) say is untrue.
const SKILL_PATH = pjoin(MCP_DIR, "skills", "markie-conventions", "SKILL.md");
const readSkill = () => readFileSync(SKILL_PATH, "utf8");

test("SKILL.md is short, points at markie_guide, and keeps the filing rules", () => {
  const skill = readSkill();
  const fm = /^---\r?\n([\s\S]*?)\r?\n---\r?\n/.exec(skill);
  assert.ok(fm, "front matter is gone");
  assert.match(fm[1], /^name: markie-conventions$/m);
  assert.match(fm[1], /^description: \S.*markie_write_md/m);
  assert.doesNotMatch(skill, /markdown-guide:start/, "the guide is no longer embedded in the skill");
  assert.ok(skill.split("\n").length < 140, "the skill grew past a screen or two; move detail into the guide");
  assert.match(skill, /markie_guide/);
  assert.match(skill, /markie:\/\/guide\/markdown/);
  assert.match(skill, /markie_check_md/);
  for (const needle of ["markie_find_md", "markie_open_in_markie", "project: bevrly", "block: checkout-redesign", "not the date"]) {
    assert.ok(skill.includes(needle), `SKILL.md lost ${needle}`);
  }
});

test("SKILL.md teaches the rich-document and link decisions", () => {
  const skill = readSkill();
  for (const needle of ["`.md`", "`.wd`", "`.csv`", "Trust this document", "markie_cloud_sync", "markdownLink", "markie_create_document", "so many words", "128,000"]) {
    assert.ok(skill.includes(needle), `SKILL.md never says ${needle}`);
  }
});

test("SKILL.md and the guide hold no em-dash, and the guide stays client-agnostic", () => {
  for (const [name, text] of [["SKILL.md", readSkill()], ["guide", MARKDOWN_GUIDE], ["instructions", INSTRUCTIONS]]) {
    assert.doesNotMatch(text, /—/, `${name} holds an em-dash`);
  }
});

// ---- The guide teaches rich documents and Darkmown ----

const WD_FENCE = /^```wd\n([\s\S]*?)\n```$/gm;
const wdExamples = (text) => [...text.matchAll(WD_FENCE)].map((m) => `${m[1]}\n`);

test("the guide chooses a format, shows the rich elements, and ends with how to send a link", () => {
  for (const heading of [
    "## The short version",
    "## Choosing a format",
    "## Structure",
    "## Elements that render",
    "## Darkmown (.wd)",
    "## Sending the document to the user",
    "## Other document types",
  ]) {
    assert.ok(MARKDOWN_GUIDE.includes(`\n${heading}\n`), `the guide lost "${heading}"`);
  }
  // One minimal example of each rich element, so an agent can copy the shape.
  for (const shape of [
    "| Option | Cost | Risk |",
    "- [x] Draft the plan",
    "> **Note:** The export runs nightly.",
    "```ts",
    "![the dashboard](demo/shot.png)",
    "https://youtu.be/dQw4w9WgXcQ",
    "[the plan](plan.md)",
    "$$",
    "[^1]: The source.",
  ]) {
    assert.ok(MARKDOWN_GUIDE.includes(shape), `the guide never shows ${shape}`);
  }
});

test("the guide says what does not exist, so an agent does not write it", () => {
  assert.match(MARKDOWN_GUIDE, /> \[!NOTE\]/);
  assert.match(MARKDOWN_GUIDE, /callouts?/i);
  assert.match(MARKDOWN_GUIDE, /mermaid/);
  assert.match(MARKDOWN_GUIDE, /emoji shortcodes/);
  assert.match(MARKDOWN_GUIDE, /heading anchors/);
  assert.match(MARKDOWN_GUIDE, /placeholder token/);
  assert.match(MARKDOWN_GUIDE, /Trust this document/);
  assert.match(MARKDOWN_GUIDE, /128,000 characters and 5,000 lines/);
  for (const unsupported of [":if", "@loop", "@include", ":store", "persist", ":fetch", "format pipes", "sum(rows, field)"]) {
    assert.ok(MARKDOWN_GUIDE.includes(unsupported), `the guide never warns about ${unsupported}`);
  }
});

test("the guide tells an agent to paste markdownLink, locally and remotely, and public links only on request", () => {
  for (const needle of [
    "markie_write_document",
    "markie_cloud_sync",
    "markdownLink",
    "privateLink",
    "markie_create_document",
    "markie_update_document",
    "2 MB",
    "in so many words",
    "create: true",
  ]) {
    assert.ok(MARKDOWN_GUIDE.includes(needle), `the guide never says ${needle}`);
  }
});

test("the handshake carries the format choice, the link flow and the unsupported list", () => {
  const essentials = guideEssentials();
  for (const needle of ["`.wd`", "`.md`", "markdownLink", "markie_cloud_sync", "markie_create_document", "`:if`", "callouts"]) {
    assert.ok(essentials.includes(needle), `the short version never says ${needle}`);
  }
  assert.match(INSTRUCTIONS, /markdownLink/);
  assert.match(INSTRUCTIONS, /Darkmown/);
});

// The guide is shipped to every agent. An example it prints that the compiler
// rejects is a document that looks broken to a person who never sees the guide.
// This is the first line of defence and runs wherever the MCP tests run. The
// full check, through the app's own sanitizer and runtime, is
// src/lib/darkmown/agent-guide.test.ts.
test("every Darkmown example in the guide and the skill compiles with the pinned compiler", () => {
  const examples = [...wdExamples(MARKDOWN_GUIDE), ...wdExamples(readSkill())];
  assert.ok(examples.length >= 9, `expected at least nine examples, found ${examples.length}`);
  for (const source of examples) {
    let compiled;
    assert.doesNotThrow(() => {
      compiled = compileFromMemory({ "site/pages/document.wd": source }, "site/pages/document.wd", { cwd: "/" });
    }, source);
    assert.deepEqual([...compiled.warnings], [], `the compiler warned about:\n${source}`);
    assert.ok(source.length < 128_000 && source.split("\n").length < 5_000);
  }
});

test("a broken Darkmown example would fail the same check", () => {
  // The guard is only worth having if it can fail.
  assert.throws(() => compileFromMemory({ "site/pages/document.wd": ":state\n" }, "site/pages/document.wd", { cwd: "/" }), /WD201/);
});

// The hosted tools are whatever the contract's "Tools:" list under "Hosted MCP"
// says, so a tool the server adds or renames is a test failure here and not a
// guide that names something that is not there.
const CONTRACT_PATH = pjoin(MCP_DIR, "..", "docs", "mobile", "AGENT-LINKS-CONTRACT.md");
function hostedToolNames() {
  const contract = readFileSync(CONTRACT_PATH, "utf8");
  const section = contract.slice(contract.indexOf("### Hosted MCP"));
  const lines = section.slice(section.indexOf("- Tools:")).split("\n").slice(1);
  const names = new Set();
  for (const line of lines) {
    const m = /^ {2}- `(markie_[a-z_]+)/.exec(line);
    if (!m) break;
    names.add(m[1]);
  }
  return names;
}

test("every markie_ tool the guide, the skill and the handshake name exists", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const client = startMcpClient(home);
  try {
    await client.request("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "markie-test", version: "0.0.0" } });
    const local = new Set((await client.request("tools/list")).result.tools.map((t) => t.name));
    // The hosted endpoint's tools, which an agent reaches without this server.
    const hosted = hostedToolNames();
    assert.ok(hosted.size >= 4, `parsed only ${hosted.size} hosted tools from the contract`);
    for (const [name, text] of [["guide", MARKDOWN_GUIDE], ["skill", readSkill()], ["instructions", INSTRUCTIONS]]) {
      for (const tool of new Set(text.match(/\bmarkie_[a-z_]+\b/g))) {
        assert.ok(local.has(tool) || hosted.has(tool), `${name} names ${tool}, which is not a tool`);
      }
    }
  } finally {
    client.close();
    rmSync(home, { recursive: true, force: true });
  }
});

test("the cloud, write and guide tool descriptions tell agents to paste markdownLink, sync .wd and write rich documents", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const client = startMcpClient(home);
  try {
    await client.request("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "markie-test", version: "0.0.0" } });
    const tools = (await client.request("tools/list")).result.tools;
    const description = (name) => tools.find((t) => t.name === name).description;

    assert.match(description("markie_cloud_sync"), /markdownLink/);
    assert.match(description("markie_cloud_sync"), /\.wd/);
    assert.match(description("markie_cloud_sync"), /Darkmown/);
    assert.match(description("markie_cloud_sync"), /paste it into your reply/);
    assert.match(description("markie_cloud_sync"), /markie_guide/);

    assert.match(description("markie_cloud_status"), /markdownLink/);
    assert.match(description("markie_cloud_status"), /paste it into your reply/);

    assert.match(description("markie_write_document"), /rich documents/);
    assert.match(description("markie_write_document"), /\.wd/);
    assert.match(description("markie_write_document"), /markie_guide/);
    assert.match(description("markie_write_document"), /markdownLink/);

    assert.match(description("markie_guide"), /Darkmown/);
    assert.match(description("markie_guide"), /markdownLink/);
    assert.match(description("markie_guide"), /\.wd/);

    // The public-link rule is unchanged.
    assert.match(description("markie_cloud_public_link"), /only set create when the user explicitly asked/i);

    // The link opens in the app only if it is installed; no description promises a phone.
    for (const name of ["markie_cloud_sync", "markie_cloud_status"]) {
      assert.match(description(name), /if it is installed/, `${name} overstates where the link opens`);
      assert.doesNotMatch(description(name), /on (a|their|the user's) phone/i, `${name} promises a phone`);
    }
    // The filing arguments are not for a document that goes out as a link.
    assert.match(description("markie_write_document"), /left out of a document you will send as a link/);

    // Prose the model reads: no em-dash anywhere in a description.
    for (const t of tools) assert.doesNotMatch(t.description, /—/, `${t.name} holds an em-dash`);

    const resources = await client.request("resources/list");
    assert.doesNotMatch(JSON.stringify(resources.result), /—/);
  } finally {
    client.close();
    rmSync(home, { recursive: true, force: true });
  }
});

// ---- What the guide, the skill and the handshake teach, pinned to the facts ----
//
// The facts themselves are measured by src/lib/darkmown/agent-guide.test.ts and
// src/lib/agent-guide-markdown.test.tsx. These tests make sure the three texts
// an agent reads still say them, and say the same thing as each other.

const LEAVE_OUT = /leave\s+`?project`?\s+and\s+`?block`?\s+out/i;

test("the handshake, the short version, the guide and the skill all say to leave project and block out of a link-first document", () => {
  // A client that sees only the handshake (Codex, Cursor) used to be told to
  // always declare them, then synced the file and got front matter on its page.
  for (const [name, text] of [
    ["handshake", INSTRUCTIONS],
    ["short version", guideEssentials()],
    ["guide", MARKDOWN_GUIDE],
    ["skill", readSkill()],
  ]) {
    assert.match(text, LEAVE_OUT, `${name} never says to leave project and block out`);
  }
  assert.match(INSTRUCTIONS, /markie_cloud_sync or markie_create_document\) or export/);
});

test("markie_check_md advice is the same sentence in the guide, the skill and the handshake", () => {
  const advice = /when the document has a picture, a clip or inline HTML/i;
  for (const [name, text] of [["guide", MARKDOWN_GUIDE], ["skill", readSkill()], ["handshake", INSTRUCTIONS]]) {
    assert.match(text, advice, `${name} gives different markie_check_md advice`);
  }
  // None of them tells an agent to run it on every document.
  assert.doesNotMatch(MARKDOWN_GUIDE, /markie_check_md[^.\n]*before handing/i);
  assert.doesNotMatch(readSkill(), /markie_check_md[^.\n]*(every|each|all) /i);
});

test("the guide and the skill teach addition with +, and rounding with %", () => {
  for (const [name, text] of [["guide", MARKDOWN_GUIDE], ["skill", readSkill()]]) {
    assert.ok(text.includes("total = subtotal + tax"), `${name} never shows total = subtotal + tax`);
    assert.ok(text.includes("raw - raw % 1"), `${name} never shows rounding with %`);
    assert.doesNotMatch(text, /subtract a negative|\bno addition\b|cannot add|can't add/i, `${name} says addition is impossible`);
  }
  assert.ok(MARKDOWN_GUIDE.includes(":computed raw = (3 - left) * 100 / 3"));
  assert.ok(MARKDOWN_GUIDE.includes(":computed cents = half - half % 1"));
  assert.match(MARKDOWN_GUIDE, /33\.333333333333336/);
  assert.match(MARKDOWN_GUIDE, /feed straight into `:computed`/);
});

test("the guide says which Darkmown mistakes are silent, and to declare before use", () => {
  assert.match(MARKDOWN_GUIDE, /`:input` and `:textarea` outside a form are disabled silently/);
  assert.match(MARKDOWN_GUIDE, /task list shows read-only boxes/);
  assert.match(MARKDOWN_GUIDE, /WD234/);
  assert.match(MARKDOWN_GUIDE, /prints as `\{ name \}`/);
  assert.match(MARKDOWN_GUIDE, /Declare before use/);
  assert.match(guideEssentials(), /prints as `\{ name \}`/);
});

test("the guide covers shared documents, write limits, hosted-only agents and public links", () => {
  assert.match(MARKDOWN_GUIDE, /an update fails with `shared`/);
  assert.match(MARKDOWN_GUIDE, /create a new document/i);
  assert.match(MARKDOWN_GUIDE, /Batch your edits/);
  assert.match(MARKDOWN_GUIDE, /60 an hour per token, 200 an hour per user, 50 MB a day per user, 20 MB a day per token/);
  assert.match(MARKDOWN_GUIDE, /it disappears from `markie_read_my_document` and `markie_list_my_documents`/);
  assert.match(MARKDOWN_GUIDE, /Agents using only the hosted tools can skip: markie_check_md, markie_check_wd, workspace folders, the Other document types table, front-matter filing\./);
  assert.match(MARKDOWN_GUIDE, /The hosted tools cannot make a public link\./);
  assert.match(readSkill(), /The hosted tools\s+cannot make a public link\./);
  assert.match(readSkill(), /`shared`/);
});

test("nothing promises a phone, and a .wd is said to show its source on the web", () => {
  const dir = "markie_cloud_sync";
  for (const [name, text] of [["guide", MARKDOWN_GUIDE], ["skill", readSkill()], ["handshake", INSTRUCTIONS]]) {
    assert.doesNotMatch(text, /on (a|their|the user's) phone/i, `${name} promises a phone`);
    assert.doesNotMatch(text, /any browser or phone/i, `${name} promises a phone`);
  }
  assert.match(MARKDOWN_GUIDE, /opens in the Markie app if it is installed|in the Markie app if it is installed/);
  assert.match(MARKDOWN_GUIDE, /a `\.wd` on the web shows its source/);
  assert.match(MARKDOWN_GUIDE, /prefer `\.md`/);
  assert.match(readSkill(), /a `\.wd` on the web shows its source/);
  assert.ok(dir);
});

test("the guide stays about 20k characters", () => {
  // It was 29.0k. Agents read all of it; every sentence has to earn its place.
  assert.ok(MARKDOWN_GUIDE.length < 23_000, `the guide is ${MARKDOWN_GUIDE.length} characters; cut rationale before adding more`);
});

// ---- markie_check_md (mcp/check-md.mjs) ----

const DOC = "/home/u/notes/report.md";
// A stub filesystem: only these paths exist, so a test says what it means.
const present = (...paths) => {
  const set = new Set(paths);
  return (p) => set.has(p);
};
const checkOpts = (...paths) => ({ exists: present(...paths) });

test("check-md names the kind of every target it finds", () => {
  const md = [
    "![a](shot.png)",
    "![b](clip.mp4)",
    "![c](memo.mp3)",
    "[d](archive.zip)",
    "[e](https://example.com)",
    "![f](data:image/png;base64,iVBORw0KGgo=)",
    "[g](#section)",
    "[h](other.md)",
  ].join("\n\n");
  const r = checkMarkdown(md, DOC, checkOpts(
    "/home/u/notes/shot.png",
    "/home/u/notes/clip.mp4",
    "/home/u/notes/memo.mp3",
    "/home/u/notes/archive.zip",
    "/home/u/notes/other.md"
  ));
  assert.deepEqual(
    r.targets.map((t) => t.kind),
    ["image", "video", "audio", "file", "remote", "data", "anchor", "document"]
  );
  // Local targets carry a resolved path; the ones that name where they live do not.
  assert.equal(r.targets[0].resolved, "/home/u/notes/shot.png");
  assert.equal(r.targets[4].resolved, undefined);
  assert.equal(r.targets[5].resolved, undefined);
  assert.equal(r.targets[6].resolved, undefined);
  assert.equal(r.ok, true);
});

test("check-md follows a file: URL to the path it names", () => {
  // The absolute-path mistake in its other costume: an agent that saved a
  // screenshot to a temp folder and linked to it by URL.
  const r = checkMarkdown("![a](file:///tmp/shot.png)\n", DOC, checkOpts("/tmp/shot.png"));
  assert.equal(r.targets[0].kind, "image");
  assert.equal(r.targets[0].resolved, "/tmp/shot.png");
  assert.equal(r.targets[0].exists, true);
  assert.equal(r.targets[0].insideDocFolder, false);
  assert.equal(r.counts.outsideFolder, 1);
});

test("check-md fails a document whose picture is not there", () => {
  const r = checkMarkdown("![a](shot.png)\n", DOC, checkOpts());
  assert.equal(r.ok, false);
  assert.equal(r.counts.missing, 1);
  assert.equal(r.targets[0].exists, false);
  assert.match(r.targets[0].warnings[0], /No file at this path/);
  assert.match(r.summary, /shot\.png/);
});

test("check-md fails an embed of a kind Markie cannot draw, and passes the link form", () => {
  const embed = checkMarkdown("![the report](report.pdf)\n", DOC, checkOpts("/home/u/notes/report.pdf"));
  assert.equal(embed.ok, false);
  assert.equal(embed.counts.undisplayable, 1);
  assert.equal(embed.targets[0].kind, "file");
  assert.equal(embed.targets[0].displayable, false);
  assert.match(embed.targets[0].warnings[0], /embeds pictures, video and audio only/);

  const link = checkMarkdown("[the report](report.pdf)\n", DOC, checkOpts("/home/u/notes/report.pdf"));
  assert.equal(link.ok, true);
  assert.equal(link.counts.undisplayable, 0);
});

test("check-md warns about a target outside the document's folder without guessing", () => {
  const md = "![a](/Users/somebody/Desktop/shot.png)\n\n![b](../assets/logo.png)\n";
  const r = checkMarkdown(md, DOC, checkOpts("/Users/somebody/Desktop/shot.png", "/home/u/assets/logo.png"));
  assert.equal(r.counts.outsideFolder, 2);
  assert.equal(r.targets[0].insideDocFolder, false);
  for (const t of r.targets) {
    assert.match(t.warnings[0], /Markie workspace folders/);
    assert.match(t.warnings[0], /cannot see which folders those are/);
  }
  // A warning, never a verdict: the MCP does not know the workspace folders,
  // so it must not fail a document that is very likely fine.
  assert.equal(r.ok, true);
  assert.match(r.summary, /outside the document's folder/);
});

// A sized picture is written as its tag (src/lib/rich-media-html.ts), so the
// file behind it is exactly as missing as one written with markdown syntax.
test("check-md checks the src of a lone picture or clip tag, and never flags the tag", () => {
  const md = [
    '<img src="demo/shot.png" alt="beside" width="240">',
    "",
    '<video src="demo/clip.mp4" width="320" controls></video>',
  ].join("\n");
  const ok = checkMarkdown(md, DOC, checkOpts("/home/u/notes/demo/shot.png", "/home/u/notes/demo/clip.mp4"));
  assert.deepEqual(ok.html, []);
  assert.deepEqual(ok.targets.map((t) => [t.kind, t.embed, t.exists]), [
    ["image", true, true],
    ["video", true, true],
  ]);
  assert.equal(ok.ok, true);

  const missing = checkMarkdown(md, DOC, checkOpts());
  assert.equal(missing.ok, false);
  assert.equal(missing.counts.missing, 2);
  assert.deepEqual(missing.html, []);
});

// An aligned paragraph or heading is the other block the editor owns.
test("check-md leaves an aligned block alone, and holds one that is written loosely", () => {
  const clean = [
    '<p style="text-align: center;">Signed off</p>',
    "",
    '<h2 style="text-align: right;">Appendix</h2>',
    "",
    '<p style="text-align: center">no semicolon is fine</p>',
  ].join("\n");
  assert.deepEqual(checkMarkdown(clean, DOC, checkOpts()).html, []);

  // A class, or single quotes, and it is ordinary raw HTML again: still fine in
  // an export, a placeholder in Rich.
  const loose = "<p class=\"x\" style=\"text-align: center;\">centered</p>\n";
  const r = checkMarkdown(loose, DOC, checkOpts());
  assert.deepEqual(r.html.map((h) => [h.tag, h.effect]), [["p", "held"]]);
  assert.match(r.html[0].note, /placeholder/);
  assert.match(r.html[0].note, /render it/);
  assert.equal(r.ok, true);
});

test("check-md says both halves for an inline tag Rich does not keep", () => {
  const md = [
    "Press <kbd>Cmd</kbd> and H<sub>2</sub>O.",       // 1
    "",                                                // 2
    "A <b>bold</b> word.",                             // 3
    "",                                                // 4
    "A <small>small</small> word.",                    // 5
    "",                                                // 6
    'A <span style="background-color: #fee">bg</span> word.', // 7
  ].join("\n");
  const r = checkMarkdown(md, DOC, checkOpts());
  assert.deepEqual(
    r.html.map((h) => [h.tag, h.line, h.effect]),
    [
      ["kbd", 1, "unwrapped"],
      ["sub", 1, "unwrapped"],
      ["b", 3, "rewritten"],
      ["small", 5, "unwrapped"],
      ["span", 7, "unwrapped"],
    ]
  );
  // A kbd renders in an export; a small does not. Both halves, every time.
  assert.match(r.html[0].note, /renders in exports and shared pages/);
  assert.match(r.html[0].note, /Rich drops the tag/);
  assert.match(r.html[3].note, /dropped by exports/);
  assert.match(r.html[2].note, /Nothing is lost/);
  // None of this is a broken document.
  assert.equal(r.ok, true);
  assert.equal(r.counts.htmlDropped, 0);
  assert.match(r.summary, /render differently in Rich and in exports/);
});

test("check-md leaves the tags Rich keeps exactly as written alone", () => {
  const md = [
    "A <mark>flagged</mark> word.",
    "",
    "An <u>underlined</u> word.",
    "",
    'A <span style="color: #b91c1c">red</span> word.',
    "",
    'A <span style="font-family: Georgia">serif</span> word.',
    "",
    'A <span style="font-size: 24px">big</span> word.',
    "",
    '<mark data-color="#fde68a" style="background-color: rgb(253, 230, 138); color: inherit;">as Markie writes it</mark>',
  ].join("\n");
  const r = checkMarkdown(md, DOC, checkOpts());
  // The last one starts its line, which makes it a block whatever the tag is.
  assert.deepEqual(r.html.map((h) => [h.tag, h.form, h.effect]), [["mark", "block", "held"]]);
  assert.equal(r.ok, true);
});

test("check-md fails a document carrying markup that renders nowhere", () => {
  const md = [
    "# Report",                                  // 1
    "",                                          // 2
    "<script>alert(1)</script>",                 // 3
    "",                                          // 4
    '<iframe src="https://example.com"></iframe>', // 5
    "",                                          // 6
    "<style>p{color:red}</style>",               // 7
    "",                                          // 8
    '<img src="shot.png" onerror="alert(1)">',   // 9
  ].join("\n");
  const r = checkMarkdown(md, DOC, checkOpts("/home/u/notes/shot.png"));
  assert.deepEqual(
    r.html.map((h) => [h.tag, h.line, h.effect]),
    [
      ["script", 3, "dropped"],
      ["iframe", 5, "dropped"],
      ["style", 7, "dropped"],
      ["img", 9, "dropped"],
    ]
  );
  assert.match(r.html[3].note, /on\.\.\.= handler/);
  // A <style> block is gone with its contents; the renderers strip it the way
  // they strip a script.
  assert.match(r.html[2].note, /renders nowhere/);
  assert.equal(r.counts.htmlDropped, 4);
  assert.equal(r.ok, false);
  assert.match(r.summary, /renders nowhere/);
});

test("check-md finds a script hiding inside a block it would otherwise just hold", () => {
  const md = ['<div class="wrap">', "<script>alert(1)</script>", "</div>"].join("\n");
  const r = checkMarkdown(md, DOC, checkOpts());
  assert.deepEqual(
    r.html.map((h) => [h.tag, h.line, h.effect]),
    [["div", 1, "held"], ["script", 2, "dropped"]]
  );
  assert.equal(r.ok, false);
});

test("check-md fails a javascript: link, which works in neither place", () => {
  const r = checkMarkdown("[click](javascript:alert(1))\n", DOC, checkOpts());
  assert.equal(r.targets[0].unsafe, true);
  assert.equal(r.counts.unsafe, 1);
  assert.match(r.targets[0].warnings[0], /works nowhere/);
  assert.equal(r.ok, false);
});

test("check-md ignores comments and anything inside code", () => {
  const md = [
    "<!-- a note to nobody -->",
    "",
    "Inline `<div>` and `![x](nope.png)` are code, not markup.",
    "",
    "```markdown",
    "![example](example.png)",
    "<section>",
    "```",
    "",
    "Real text.",
  ].join("\n");
  const r = checkMarkdown(md, DOC, checkOpts());
  assert.deepEqual(r.html, []);
  assert.deepEqual(r.targets, []);
  assert.equal(r.ok, true);
});

test("check-md reads the angle-bracket target form, and resolves a nested folder", () => {
  const md = "![a](<demo/my shot.png>)\n\n![b](assets/logo.svg)\n";
  const r = checkMarkdown(md, DOC, checkOpts("/home/u/notes/demo/my shot.png", "/home/u/notes/assets/logo.svg"));
  assert.equal(r.targets[0].raw, "demo/my shot.png");
  assert.equal(r.targets[0].exists, true);
  assert.equal(r.targets[0].insideDocFolder, true);
  assert.equal(r.targets[1].kind, "image");
  // The angle-bracket form is a link target, never a <demo> tag.
  assert.deepEqual(r.html, []);
  assert.equal(r.ok, true);
});

test("check-md says nothing is wrong with a document that is fine", () => {
  const md = [
    "# Report",
    "",
    "Some **bold** text with a <mark>flagged</mark> phrase and a [link](https://example.com).",
    "",
    "![the dashboard](demo/shot.png)",
    "",
    '<img src="demo/detail.png" alt="detail" width="240">',
    "",
    '<p style="text-align: center;">Signed off by the team</p>',
    "",
    "https://youtu.be/dQw4w9WgXcQ",
    "",
    "| a | b |",
    "| --- | --- |",
    "| 1 | 2 |",
  ].join("\n");
  const r = checkMarkdown(md, DOC, checkOpts("/home/u/notes/demo/shot.png", "/home/u/notes/demo/detail.png"));
  assert.equal(r.ok, true);
  assert.deepEqual(r.html, []);
  assert.equal(r.counts.missing, 0);
  // Two pictures and one link. A bare address is not a target: it names where
  // it lives, exactly as localAssetCount treats it.
  assert.equal(r.counts.targets, 3);
  assert.match(r.summary, /Everything in this document displays/);
});

test("check-md needs the document's path, because relative targets have nothing else", () => {
  assert.throws(() => checkMarkdown("![a](x.png)", ""), /absolute path/);
});


test("MCP serves the guide as a resource and as a tool, and checks a real file", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const client = startMcpClient(home);
  try {
    const init = await client.request("initialize", {
      protocolVersion: "2024-11-05",
      capabilities: {},
      clientInfo: { name: "markie-test", version: "0.0.0" },
    });
    assert.deepEqual(init.result.capabilities, { tools: {}, resources: {} });

    const tools = await client.request("tools/list");
    const names = tools.result.tools.map((t) => t.name);
    assert.ok(names.includes("markie_check_md"), names.join(","));
    assert.ok(names.includes("markie_guide"), names.join(","));

    const resources = await client.request("resources/list");
    assert.deepEqual(resources.result.resources.map((r) => r.uri), [GUIDE_URI]);
    const read = await client.request("resources/read", { uri: GUIDE_URI });
    assert.equal(read.result.contents[0].text, MARKDOWN_GUIDE);
    const missing = await client.request("resources/read", { uri: "markie://guide/nope" });
    assert.match(missing.error.message, /Unknown resource/);

    const guide = await client.callTool("markie_guide", {});
    assert.equal(guide.result.content[0].text, MARKDOWN_GUIDE);

    // A real document, on disk: one picture that exists, one that does not, a
    // block that renders in an export but not in Rich, and one that renders
    // nowhere.
    mkdirSync(pjoin(home, "notes"), { recursive: true });
    writeFileSync(pjoin(home, "notes", "here.png"), "not really a png");
    const doc = pjoin(home, "notes", "report.md");
    writeFileSync(
      doc,
      "![a](here.png)\n\n<img src=\"gone.png\" width=\"240\">\n\n<div>x</div>\n\n<script>x</script>\n"
    );
    const res = await client.callTool("markie_check_md", { path: doc });
    const report = JSON.parse(res.result.content[0].text);
    assert.equal(report.ok, false);
    assert.equal(report.counts.missing, 1);
    assert.equal(report.counts.html, 2);
    assert.equal(report.counts.htmlDropped, 1);
    assert.equal(report.targets[0].exists, true);
    // The width tag's src is checked exactly like the markdown form's.
    assert.equal(report.targets[1].raw, "gone.png");
    assert.equal(report.targets[1].exists, false);

    // The read guard is the same one markie_read_md uses.
    const outside = await client.callTool("markie_check_md", { path: "/etc/hosts" });
    assert.match(outside.result.content[0].text, /only \.md, \.markdown, or \.mdx/);
  } finally {
    client.close();
    rmSync(home, { recursive: true, force: true });
  }
});


// ---- Every document type (find, search, read, safe write, open) ----

// A minimal DOCX: the one part the extractor reads, deflated, in a real ZIP
// container. Built here so the test needs nothing outside node: builtins.
async function tinyDocx(paragraphs) {
  const { deflateRawSync } = await import("node:zlib");
  const xml =
    '<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>' +
    paragraphs.map((p) => `<w:p><w:r><w:t>${p}</w:t></w:r></w:p>`).join("") +
    "</w:body></w:document>";
  const name = Buffer.from("word/document.xml");
  const data = deflateRawSync(Buffer.from(xml));
  const local = Buffer.alloc(30);
  local.writeUInt32LE(0x04034b50, 0);
  local.writeUInt16LE(20, 4);
  local.writeUInt16LE(8, 8);
  local.writeUInt32LE(data.length, 18);
  local.writeUInt32LE(xml.length, 22);
  local.writeUInt16LE(name.length, 26);
  const central = Buffer.alloc(46);
  central.writeUInt32LE(0x02014b50, 0);
  central.writeUInt16LE(20, 4);
  central.writeUInt16LE(20, 6);
  central.writeUInt16LE(8, 10);
  central.writeUInt32LE(data.length, 20);
  central.writeUInt32LE(xml.length, 24);
  central.writeUInt16LE(name.length, 28);
  central.writeUInt32LE(0, 42);
  const centralOffset = local.length + name.length + data.length;
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(1, 8);
  end.writeUInt16LE(1, 10);
  end.writeUInt32LE(central.length + name.length, 12);
  end.writeUInt32LE(centralOffset, 16);
  return Buffer.concat([local, name, data, central, name, end]);
}

test("the MCP format table stays in sync with the app's device index", async () => {
  const { createRequire } = await import("node:module");
  const mdindex = createRequire(import.meta.url)("../electron/mdindex.js");
  const docText = createRequire(import.meta.url)("./doc-text.cjs");
  assert.equal(docText.DOC_EXT_RE.source, mdindex.DOC_EXT_RE.source, "DOC_EXT_RE drifted from electron/mdindex.js");
  for (const ext of Object.keys(docText.FORMAT_BY_EXT)) {
    for (const name of [`a.${ext}`, `A.${ext.toUpperCase()}`]) {
      assert.equal(docText.formatOf(name), mdindex.formatOf(name), `formatOf(${name}) drifted`);
      assert.equal(docText.DOC_RE.test(name), mdindex.DOC_RE.test(name), `DOC_RE(${name}) drifted`);
    }
  }
  // Bare names: README and LICENSE are text in both, anything else is not.
  for (const name of ["README", "readme", "LICENSE", "/repo/License", "README.md", "Makefile", "COPYING", ".readme"]) {
    assert.equal(docText.formatOf(name), mdindex.formatOf(name), `formatOf(${name}) drifted`);
    assert.equal(docText.DOC_RE.test(name), mdindex.DOC_RE.test(name), `DOC_RE(${name}) drifted`);
  }
  assert.equal(docText.formatOf("README"), "text");
  assert.equal(docText.formatOf("Cargo.toml"), "text");
  assert.equal(docText.formatOf("data.tsv"), "csv");
  assert.equal(docText.formatOf("notes.pdf"), null);
  assert.equal(docText.formatOf("Makefile"), null);
  assert.equal(docText.formatOf("a.constructor"), null);
  // Every format the index produces is one an agent can ask for.
  assert.deepEqual([...new Set(Object.values(docText.FORMAT_BY_EXT))].sort(), [...READ_FORMATS].sort());
});

test("guardPath reads every indexed format when asked, and still only markdown by default", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  try {
    for (const rel of ["a.txt", "b.csv", "c.json", "d.yml", "e.xml", "f.wd", "g.docx", "h.doc", "i.rtf", "j.odt", "k.htm", "l.log"]) {
      const r = guardPath(pjoin(home, "docs", rel), home, { formats: READ_FORMATS });
      assert.equal(r.ok, true, `${rel} should be readable: ${r.error}`);
    }
    assert.equal(guardPath(pjoin(home, "docs", "g.docx"), home, { formats: READ_FORMATS }).format, "docx");
    assert.equal(guardPath(pjoin(home, "docs", "a.txt"), home).ok, false);
    const pdf = guardPath(pjoin(home, "docs", "x.pdf"), home, { formats: READ_FORMATS });
    assert.equal(pdf.ok, false);
    assert.match(pdf.error, /only \.md, .*\.docx.*files are allowed/);
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("guardPath never writes a package format, whatever list the caller passes", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  try {
    for (const rel of ["g.docx", "h.doc", "i.rtf", "j.odt", "k.html"]) {
      const r = guardPath(pjoin(home, rel), home, { mode: "write", formats: READ_FORMATS });
      assert.equal(r.ok, false, `${rel} must not be writable`);
    }
    for (const rel of ["a.txt", "b.csv", "c.json", "d.yaml", "e.xml", "f.wd", "g.md"]) {
      assert.equal(guardPath(pjoin(home, rel), home, { mode: "write", formats: WRITE_FORMATS }).ok, true, rel);
    }
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("text-format writes keep every markdown fence: home only, no excluded or skill folders, no symlink escape", () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const outside = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-out-")));
  try {
    const opts = { mode: "write", formats: WRITE_FORMATS };
    assert.match(guardPath(pjoin(outside, "x.json"), home, opts).error, /inside your home folder/);
    assert.match(guardPath(pjoin(home, "app", "node_modules", "x.json"), home, opts).error, /excluded directory/);
    assert.match(guardPath(pjoin(home, ".config", "x.yaml"), home, opts).error, /excluded directory/);
    assert.match(guardPath(pjoin(home, ".claude", "skills", "k", "notes.txt"), home, opts).error, /agent\/skill files is disabled/);
    symlinkSync(outside, pjoin(home, "escape"));
    assert.match(guardPath(pjoin(home, "escape", "x.csv"), home, opts).error, /inside your home folder/);
    // A .txt name that is really a link to a Word file is judged as the Word file.
    writeFileSync(pjoin(home, "real.docx"), "x");
    symlinkSync(pjoin(home, "real.docx"), pjoin(home, "alias.txt"));
    assert.equal(guardPath(pjoin(home, "alias.txt"), home, opts).ok, false);
  } finally {
    rmSync(home, { recursive: true, force: true });
    rmSync(outside, { recursive: true, force: true });
  }
});

test("parseFormats accepts index format ids and names an unknown one", () => {
  assert.equal(parseFormats(undefined), null);
  assert.equal(parseFormats([]), null);
  assert.deepEqual(parseFormats("docx"), ["docx"]);
  assert.deepEqual(parseFormats(["docx", "rtf", "docx"]), ["docx", "rtf"]);
  assert.throws(() => parseFormats(["pdf"]), /Unknown format "pdf"\. Use any of: markdown/);
  assert.throws(() => parseFormats([3]), /Unknown format 3/);
});

test("a write aimed at a package format is refused in plain words", () => {
  for (const [name, why] of [
    ["/h/report.docx", /Word document/],
    ["/h/report.ODT", /OpenDocument/],
    ["/h/memo.rtf", /control words/],
    ["/h/old.doc", /legacy Word/],
    ["/h/page.html", /read-only/],
  ]) {
    const message = readOnlyWriteRefusal(name);
    assert.match(message, why, name);
    assert.match(message, /markie_read_document/);
    assert.match(message, /Nothing was written/);
    assert.doesNotMatch(message, /—/);
  }
  assert.equal(readOnlyWriteRefusal("/h/notes.txt"), null);
  assert.equal(readOnlyWriteRefusal("/h/notes.md"), null);
  assert.equal(readOnlyWriteRefusal(undefined), null);
});

test("the guide's document-type table says what the tools enforce", () => {
  for (const id of READ_FORMATS) {
    const row = MARKDOWN_GUIDE.split("\n").find((line) => line.startsWith(`| \`${id}\` |`));
    assert.ok(row, `the guide has no row for ${id}`);
    const cells = row.split("|").map((c) => c.trim()).filter(Boolean);
    const writes = cells[4].startsWith("yes");
    assert.equal(writes, WRITE_FORMATS.includes(id), `the guide's write column for ${id} is wrong`);
    assert.equal(cells[3] === "no", id === "doc", `the guide's read column for ${id} is wrong`);
  }
});

test("checkWritableContent validates JSON, refuses control bytes, and caps the size", () => {
  assert.equal(checkWritableContent('{"a": [1, 2]}', "json"), null);
  assert.match(checkWritableContent("{a: 1}", "json"), /not valid JSON/);
  assert.match(checkWritableContent("", "json"), /not valid JSON/);
  // YAML and XML are left alone: checking them needs a parser.
  assert.equal(checkWritableContent("a: [unclosed", "yaml"), null);
  assert.equal(checkWritableContent("tab\there\r\nform\ffeed", "text"), null);
  assert.match(checkWritableContent("a\u0000b", "text"), /control characters/);
  assert.match(checkWritableContent("x".repeat(4 * 1024 * 1024 + 1), "csv"), /write limit/);
});

test("MCP finds, searches, reads, writes and opens every document type, inside the same fences", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const outside = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-out-")));
  const client = startMcpClient(home, { isolate: true });
  try {
    const docs = pjoin(home, "docs");
    mkdirSync(docs, { recursive: true });
    const at = (name, body, seconds) => {
      const full = pjoin(docs, name);
      writeFileSync(full, body);
      const { utimesSync } = process.getBuiltinModule("node:fs");
      utimesSync(full, seconds, seconds);
      return full;
    };
    const docx = at("board.docx", await tinyDocx(["Northwind budget approved", "Second paragraph"]), 5000);
    const rtf = at("memo.rtf", String.raw`{\rtf1\ansi{\fonttbl{\f0 Arial;}}The Northwind budget memo\par}`, 4000);
    const md = at("notes.md", "# Notes\nNorthwind follow-ups\n", 3000);
    const csv = at("table.csv", "name,total\nNorthwind,12\n", 2000);
    const legacy = at("old.doc", "binary soup", 1000);
    at("page.html", "<style>x{}</style><p>Hello <b>web</b></p>", 900);
    mkdirSync(pjoin(home, ".claude", "skills", "k"), { recursive: true });
    writeFileSync(pjoin(home, ".claude", "skills", "k", "SKILL.md"), "---\nname: k\ndescription: d\n---\n");
    writeFileSync(pjoin(home, ".claude", "skills", "k", "config.json"), "{}");
    writeFileSync(pjoin(outside, "secret.txt"), "outside");

    await client.request("initialize", {
      protocolVersion: "2024-11-05",
      capabilities: {},
      clientInfo: { name: "markie-test", version: "0.0.0" },
    });
    const call = async (name, args) => {
      const res = await client.callTool(name, args);
      return { error: res.result.isError === true, text: res.result.content[0].text };
    };
    const json = async (name, args) => JSON.parse((await call(name, args)).text);

    // Old tool names survive beside the new ones.
    const names = (await client.request("tools/list")).result.tools.map((t) => t.name);
    for (const n of [
      "markie_find_documents", "markie_search_documents", "markie_read_document", "markie_write_document",
      "markie_find_md", "markie_read_md", "markie_write_md", "markie_list_skills", "markie_open_in_markie",
      "markie_check_md", "markie_guide",
    ]) assert.ok(names.includes(n), `${n} missing from tools/list`);

    // Find: every format, a format filter, and markdown-only for the old name.
    const all = await json("markie_find_documents", { query: "docs" });
    assert.deepEqual(all.files.map((f) => f.name), ["board.docx", "memo.rtf", "notes.md", "table.csv", "old.doc", "page.html"]);
    assert.equal(all.files[0].format, "docx");
    assert.equal(all.files[0].mtime, new Date(5000 * 1000).toISOString());
    const onlyWord = await json("markie_find_documents", { formats: ["docx", "doc"] });
    assert.deepEqual(onlyWord.files.map((f) => f.path), [docx, legacy]);
    const mdOnly = await json("markie_find_md", { query: "docs" });
    assert.deepEqual(mdOnly.files, [{ path: md, name: "notes.md", dir: docs }]);
    const badFormat = await call("markie_find_documents", { formats: ["pdf"] });
    assert.equal(badFormat.error, true);
    assert.match(badFormat.text, /Unknown format "pdf"/);

    // Search: inside Word and RTF bodies, ranked and excerpted like the app.
    const found = await json("markie_search_documents", { query: "northwind budget" });
    assert.deepEqual(found.results.map((r) => r.name), ["board.docx", "memo.rtf"]);
    assert.match(found.results[0].excerpt, /Northwind budget approved/);
    assert.deepEqual(Object.keys(found.results[0]).sort(), ["excerpt", "format", "mtime", "name", "path"]);
    const filtered = await json("markie_search_documents", { query: "northwind", formats: ["csv", "markdown"] });
    assert.deepEqual(filtered.results.map((r) => r.name), ["notes.md", "table.csv"]);
    // Legacy .doc has no extractable text, but its name still matches.
    const named = await json("markie_search_documents", { query: "old.doc" });
    assert.deepEqual(named.results.map((r) => r.name), ["old.doc"]);
    assert.equal((await call("markie_search_documents", { query: "  " })).error, true);

    // Read: text as written, packages as labelled extracted text, .doc refused honestly.
    assert.equal((await call("markie_read_document", { path: csv })).text, "name,total\nNorthwind,12\n");
    const wordText = (await call("markie_read_document", { path: docx })).text;
    assert.match(wordText, /^\[Extracted read-only text from a Word document \(\.docx\)\./);
    assert.match(wordText, /cannot be written back/);
    assert.match(wordText, /Northwind budget approved\nSecond paragraph$/);
    assert.match((await call("markie_read_document", { path: rtf })).text, /RTF[\s\S]*The Northwind budget memo$/i);
    assert.match((await call("markie_read_document", { path: pjoin(docs, "page.html") })).text, /HTML page[\s\S]*Hello web$/);
    const doc = await call("markie_read_document", { path: legacy });
    assert.equal(doc.error, true);
    assert.match(doc.text, /Legacy Word \.doc files cannot be read through MCP/);
    assert.match((await call("markie_read_document", { path: pjoin(outside, "secret.txt") })).text, /inside your home folder/);
    symlinkSync(pjoin(outside, "secret.txt"), pjoin(home, "link.txt"));
    assert.match((await call("markie_read_document", { path: pjoin(home, "link.txt") })).text, /inside your home folder/);

    // Write: text formats only, JSON checked, nothing written on refusal.
    const cfg = pjoin(home, "work", "config.json");
    assert.equal((await call("markie_write_document", { path: cfg, content: '{"ok": true}\n' })).error, false);
    assert.equal(readFileSync(cfg, "utf8"), '{"ok": true}\n');
    const badJson = await call("markie_write_document", { path: pjoin(home, "work", "bad.json"), content: "{nope" });
    assert.equal(badJson.error, true);
    assert.match(badJson.text, /not valid JSON[\s\S]*Nothing was written/);
    assert.equal(existsSync(pjoin(home, "work", "bad.json")), false);
    const before = readFileSync(docx);
    const word = await call("markie_write_document", { path: docx, content: "plain" });
    assert.equal(word.error, true);
    assert.match(word.text, /does not write \.docx files through MCP/);
    assert.deepEqual(readFileSync(docx), before);
    assert.match((await call("markie_write_document", { path: rtf, content: "x" })).text, /does not write \.rtf/);
    const tagged = await call("markie_write_document", { path: pjoin(home, "work", "n.txt"), content: "x", project: "p" });
    assert.match(tagged.text, /markdown front matter/);
    assert.equal(existsSync(pjoin(home, "work", "n.txt")), false);
    await call("markie_write_document", { path: pjoin(home, "work", "plan.md"), content: "# Plan\n", project: "bevrly", block: "checkout" });
    assert.match(readFileSync(pjoin(home, "work", "plan.md"), "utf8"), /^---\nmarkie:\n  project: bevrly\n  block: checkout\n---\n# Plan/);
    assert.match((await call("markie_write_document", { path: pjoin(home, ".claude", "skills", "k", "x.txt"), content: "x" })).text, /agent\/skill files is disabled/);
    symlinkSync(outside, pjoin(home, "escape"));
    assert.match((await call("markie_write_document", { path: pjoin(home, "escape", "x.yaml"), content: "a: 1" })).text, /inside your home folder/);
    assert.equal(existsSync(pjoin(outside, "x.yaml")), false);
    assert.match((await call("markie_write_document", { path: pjoin(home, "x.exe"), content: "x" })).text, /files are allowed/);
    // The old markdown tool still refuses everything else.
    assert.match((await call("markie_write_md", { path: pjoin(home, "x.txt"), content: "x" })).text, /only \.md, \.markdown, or \.mdx/);

    // Open: the guard accepts every type (a missing file proves it got past the
    // format check without launching anything), and still refuses outside home.
    assert.match((await call("markie_open_in_markie", { path: pjoin(docs, "gone.docx") })).text, /No such file/);
    assert.match((await call("markie_open_in_markie", { path: pjoin(outside, "secret.txt") })).text, /inside your home folder/);
    assert.match((await call("markie_open_in_markie", { path: pjoin(docs, "x.pdf") })).text, /files are allowed/);

    // Skills stay markdown: a JSON file in a skill folder is not a skill.
    const skills = await json("markie_list_skills", {});
    for (const group of skills) {
      for (const f of group.files) assert.match(f.path, /\.(md|markdown|mdx)$/i, f.path);
    }
  } finally {
    client.close();
    rmSync(home, { recursive: true, force: true });
    rmSync(outside, { recursive: true, force: true });
  }
});

// ---- Markie Cloud through the app's agent bridge ----

import { createServer } from "node:net";
import { findBridge, findAnyBridge, macAppBridgeDirs, askMarkie, callBridge } from "./agent-client.mjs";

// Electron's bridge by default. The Mac app's is markie-rs.sock and
// agent-bridge-a65.json in its own data folder, answering as "Markie".
function fakeBridge(dir, reply, { socketName = "agent-ab12.sock", file = "agent-bridge-ab12.json", app } = {}) {
  mkdirSync(dir, { recursive: true });
  const socket = pjoin(dir, socketName);
  const seen = [];
  const server = createServer((c) => {
    let buf = "";
    c.setEncoding("utf8");
    c.on("data", (d) => {
      buf += d;
      if (!buf.includes("\n")) return;
      const req = JSON.parse(buf.split("\n")[0]);
      seen.push(req);
      c.end(JSON.stringify(req.token === "tok" ? reply(req) : { ok: false, error: "Not authorized." }) + "\n");
    });
  });
  return new Promise((resolve) => server.listen(socket, () => {
    writeFileSync(pjoin(dir, file), JSON.stringify({ socket, token: "tok", pid: process.pid, ...(app ? { app } : {}), startedAt: "2026-10-21T00:00:00Z" }));
    resolve({ server, seen });
  }));
}

test("findBridge picks the newest live app and skips dead or foreign files", async () => {
  const dir = mkdtempSync(pjoin(tmpdir(), "mb-"));
  writeFileSync(pjoin(dir, "agent-bridge-aa.json"), JSON.stringify({ socket: "/a", token: "t", pid: 1, startedAt: "2026-10-01" }));
  writeFileSync(pjoin(dir, "agent-bridge-bb.json"), JSON.stringify({ socket: "/b", token: "t", pid: 2, startedAt: "2026-10-20" }));
  writeFileSync(pjoin(dir, "agent-bridge-cc.json"), JSON.stringify({ socket: "/c", token: "t", pid: 3, startedAt: "2026-10-21" }));
  writeFileSync(pjoin(dir, "agent-bridge-dd.json"), "{half");
  writeFileSync(pjoin(dir, "other.json"), JSON.stringify({ socket: "/x", token: "t", pid: 1 }));
  const found = await findBridge({ dir, isAlive: (pid) => pid !== 3 });
  assert.equal(found.socket, "/b");
  assert.equal(await findBridge({ dir: pjoin(dir, "missing") }), null);
  rmSync(dir, { recursive: true, force: true });
});

test("macAppBridgeDirs names the Apple silicon app's data folders, on a Mac only", () => {
  const support = pjoin("/Users/u", "Library", "Application Support");
  assert.deepEqual(macAppBridgeDirs("/Users/u", "darwin"), [pjoin(support, "Markie App", "agent"), pjoin(support, "Markie Nightly", "agent")]);
  assert.deepEqual(macAppBridgeDirs("/home/u", "linux"), []);
  assert.deepEqual(macAppBridgeDirs("C:/Users/u", "win32"), []);
});

test("findAnyBridge reaches Markie on Apple silicon, and trusts only its own socket there", async () => {
  const root = realpathSync(mkdtempSync(pjoin(tmpdir(), "mab-")));
  const electron = pjoin(root, ".markie");
  const app = pjoin(root, "Markie App", "agent");
  const nightly = pjoin(root, "Markie Nightly", "agent");
  mkdirSync(app, { recursive: true });
  mkdirSync(nightly, { recursive: true });
  const search = (isAlive = () => true) => findAnyBridge({ dir: electron, appDirs: [app, nightly], isAlive });
  const appSocket = pjoin(app, "markie-rs.sock");
  try {
    // Only the Mac app runs, and nothing is in ~/.markie: the plugin used to stop there.
    writeFileSync(pjoin(app, "agent-bridge-a65.json"), JSON.stringify({ socket: appSocket, token: "t", pid: 10, app: "Markie", startedAt: "2026-12-03T06:14:03.787461+00:00" }));
    assert.equal((await search()).socket, appSocket);
    // An entry in the Mac app's folder that names another socket or another app is never followed.
    writeFileSync(pjoin(nightly, "agent-bridge-a65.json"), JSON.stringify({ socket: pjoin(root, "elsewhere.sock"), token: "t", pid: 11, app: "Markie", startedAt: "2026-12-04T00:00:00Z" }));
    writeFileSync(pjoin(nightly, "agent-bridge-b1.json"), JSON.stringify({ socket: pjoin(nightly, "markie-rs.sock"), token: "t", pid: 12, app: "Other", startedAt: "2026-12-04T00:00:00Z" }));
    assert.equal((await search()).socket, appSocket);
    // A folder reached through a link still has to name its real socket.
    const link = pjoin(root, "linked");
    symlinkSync(app, link);
    assert.equal((await findAnyBridge({ dir: electron, appDirs: [link], isAlive: () => true })).socket, appSocket);
    // With Electron and the Mac app both running, the newer one answers, whatever its timestamp style.
    mkdirSync(electron);
    writeFileSync(pjoin(electron, "agent-bridge-cc.json"), JSON.stringify({ socket: "/e", token: "t", pid: 13, startedAt: "2026-12-05T00:00:00.000Z" }));
    assert.equal((await search()).socket, "/e");
    assert.equal((await search((pid) => pid !== 13)).socket, appSocket);
    assert.equal(await search(() => false), null);
    assert.equal(await findAnyBridge({ dir: pjoin(root, "none"), appDirs: [pjoin(root, "gone")] }), null);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("on a Mac, the cloud tools reach Markie for Apple silicon in its own data folder", { skip: process.platform !== "darwin" && "Markie for Apple silicon runs on macOS only" }, async () => {
  // A short base keeps the socket path under macOS's 104-byte limit.
  const home = realpathSync(mkdtempSync("/tmp/mma-"));
  const { server, seen } = await fakeBridge(
    pjoin(home, "Library", "Application Support", "Markie App", "agent"),
    () => ({ ok: true, result: { signedIn: true, synced: false } }),
    { socketName: "markie-rs.sock", file: "agent-bridge-a65.json", app: "Markie" },
  );
  const client = startMcpClient(home);
  try {
    await client.request("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "t", version: "0" } });
    const doc = pjoin(home, "Documents", "Markie", "plan.md");
    mkdirSync(pdirname(doc), { recursive: true });
    writeFileSync(doc, "# Plan\n");
    const res = await client.callTool("markie_cloud_status", { path: doc });
    assert.equal(res.result.isError, undefined, res.result.content?.[0]?.text);
    assert.match(res.result.content[0].text, /signedIn/);
    assert.deepEqual(seen[0], { token: "tok", method: "cloud_status", params: { path: doc } });
  } finally {
    client.close();
    server.close();
    rmSync(home, { recursive: true, force: true });
  }
});

test("askMarkie starts Markie when it is not running, and says so when it never appears", async () => {
  let launched = 0;
  await assert.rejects(
    askMarkie("cloud_status", {}, { find: async () => null, launch: () => { launched++; return true; }, waitMs: 1000, sleep: async () => {} }),
    /Markie isn't running/
  );
  assert.equal(launched, 1);
  let calls = 0;
  const info = { socket: "/s", token: "t" };
  const result = await askMarkie("cloud_status", { path: "/p" }, {
    find: async () => (++calls > 2 ? info : null),
    launch: () => true,
    sleep: async () => {},
    call: async (i, method, params) => ({ i, method, params }),
  });
  assert.deepEqual(result, { i: info, method: "cloud_status", params: { path: "/p" } });
});

test("the cloud tools reach the app with a fenced path and return its answer", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "mcpc-")));
  const { server, seen } = await fakeBridge(pjoin(home, ".markie"), (req) =>
    req.method === "cloud_sync"
      ? { ok: true, result: { synced: true, privateLink: "https://api.markiedocs.com/d/doc-1" } }
      : { ok: false, error: "The user declined to make a public link." }
  );
  const client = startMcpClient(home);
  try {
    await client.request("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "t", version: "0" } });
    const names = (await client.request("tools/list")).result.tools.map((t) => t.name);
    for (const n of ["markie_cloud_status", "markie_cloud_sync", "markie_cloud_public_link", "markie_cloud_revoke_public_link", "markie_cloud_invite"]) assert.ok(names.includes(n), n);
    const doc = pjoin(home, "Documents", "Markie", "plan.md");
    mkdirSync(pdirname(doc), { recursive: true });
    writeFileSync(doc, "# Plan\n");
    const ok = await client.callTool("markie_cloud_sync", { path: "~/Documents/Markie/plan.md" });
    assert.equal(ok.result.isError, undefined);
    assert.match(ok.result.content[0].text, /api\.markiedocs\.com\/d\/doc-1/);
    assert.deepEqual(seen[0], { token: "tok", method: "cloud_sync", params: { path: doc, agent: "t" } });
    const no = await client.callTool("markie_cloud_public_link", { path: doc, create: true });
    assert.equal(no.result.isError, true);
    assert.match(no.result.content[0].text, /declined/);
    assert.deepEqual(seen[1].params, { path: doc, create: true });
    const fenced = await client.callTool("markie_cloud_sync", { path: "/etc/hosts" });
    assert.equal(fenced.result.isError, true);
    assert.equal(seen.length, 2);
  } finally {
    client.close();
    server.close();
    rmSync(home, { recursive: true, force: true });
  }
});

// markie_cloud_invite sends real mail, so every address here is the SES
// simulator's, which delivers nowhere.
const SIM = "success@simulator.amazonses.com";

test("inviteArgs takes one address and only the viewer or editor role", () => {
  assert.deepEqual(inviteArgs({ email: `  ${SIM.toUpperCase()} `, role: "editor" }), { ok: true, email: SIM, role: "editor" });
  assert.deepEqual(inviteArgs({ email: SIM, role: "viewer" }), { ok: true, email: SIM, role: "viewer" });
  for (const email of [undefined, null, 5, "", "  ", "nobody", "a@b", "a b@example.com", `${SIM},bounce@simulator.amazonses.com`, `${SIM};x@y.z`, `${"x".repeat(250)}@a.co`]) {
    const r = inviteArgs({ email, role: "viewer" });
    assert.equal(r.ok, false, String(email));
    assert.match(r.error, /one email address/);
  }
  for (const role of [undefined, "owner", "Owner", "Editor", "admin", "", true]) {
    const r = inviteArgs({ email: SIM, role });
    assert.equal(r.ok, false, String(role));
    assert.match(r.error, /"viewer".*"editor"/);
  }
});

test("markie_cloud_invite asks the app with a fenced path, a clean address and the role, and returns its answer", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "mcpi-")));
  const doc = pjoin(home, "Documents", "Markie", "plan.md");
  const local = pjoin(home, "Documents", "Markie", "local.md");
  const { server, seen } = await fakeBridge(pjoin(home, ".markie"), (req) =>
    req.params.path === local
      ? { ok: false, error: "local.md is not in Markie Cloud yet. Sync it first with markie_cloud_sync, then invite." }
      : { ok: true, result: { privateLink: "https://markiedocs.com/d/doc-1", invited: { email: req.params.email, role: req.params.role, status: "invited" } } }
  );
  const client = startMcpClient(home);
  try {
    await client.request("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "t", version: "0" } });
    const tool = (await client.request("tools/list")).result.tools.find((t) => t.name === "markie_cloud_invite");
    assert.ok(tool, "markie_cloud_invite is listed");
    assert.deepEqual(tool.inputSchema.required, ["path", "email", "role"]);
    assert.deepEqual(tool.inputSchema.properties.role.enum, ["viewer", "editor"]);
    assert.match(tool.description, /confirm every invite/);
    assert.match(tool.description, /markie_cloud_sync first/);
    mkdirSync(pdirname(doc), { recursive: true });
    writeFileSync(doc, "# Plan\n");
    writeFileSync(local, "# Local\n");

    // Success: the app gets exactly the path, the lowercased address and the role.
    const ok = await client.callTool("markie_cloud_invite", { path: "~/Documents/Markie/plan.md", email: ` ${SIM.toUpperCase()}`, role: "editor" });
    assert.equal(ok.result.isError, undefined);
    assert.deepEqual(JSON.parse(ok.result.content[0].text).invited, { email: SIM, role: "editor", status: "invited" });
    assert.deepEqual(seen[0], { token: "tok", method: "cloud_invite", params: { path: doc, email: SIM, role: "editor" } });

    // Not synced: the app's refusal reaches the agent, naming the sync tool.
    const notSynced = await client.callTool("markie_cloud_invite", { path: local, email: SIM, role: "viewer" });
    assert.equal(notSynced.result.isError, true);
    assert.match(notSynced.result.content[0].text, /not in Markie Cloud yet\. Sync it first with markie_cloud_sync/);
    assert.equal(seen.length, 2);

    // A bad address, a bad role and a path outside the fence never reach the app.
    const badEmail = await client.callTool("markie_cloud_invite", { path: doc, email: "not an email", role: "viewer" });
    assert.equal(badEmail.result.isError, true);
    assert.match(badEmail.result.content[0].text, /one email address/);
    const badRole = await client.callTool("markie_cloud_invite", { path: doc, email: SIM, role: "owner" });
    assert.equal(badRole.result.isError, true);
    assert.match(badRole.result.content[0].text, /"viewer" \(can read\) or "editor"/);
    const fenced = await client.callTool("markie_cloud_invite", { path: "/etc/hosts", email: SIM, role: "viewer" });
    assert.equal(fenced.result.isError, true);
    assert.equal(seen.length, 2);
  } finally {
    client.close();
    server.close();
    rmSync(home, { recursive: true, force: true });
  }
});

test("markie_cloud_invite says Markie isn't running when no app answers", async () => {
  // Never launches anything here: a test must not open the real app.
  await assert.rejects(
    askMarkie("cloud_invite", { path: "/p", email: SIM, role: "viewer" }, { find: async () => null, launch: () => false }),
    /Markie isn't running\. Open the Markie app, sign in to Markie Cloud, and try again\./
  );
  // An advertised socket whose app has gone away says the same.
  const dir = realpathSync(mkdtempSync(pjoin(tmpdir(), "mcpd-")));
  try {
    await assert.rejects(
      callBridge({ socket: pjoin(dir, "gone.sock"), token: "tok" }, "cloud_invite", { path: "/p", email: SIM, role: "viewer" }, { timeoutMs: 2000 }),
      /Markie isn't running/
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a write tells a running Markie which agent wrote which bytes, before it writes", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "mcpw-")));
  const doc = pjoin(home, "Documents", "Markie", "plan.md");
  let fileExistedAtNote = null;
  const { server, seen } = await fakeBridge(pjoin(home, ".markie"), () => {
    // The note arrives before the bytes land, so Markie can keep the old text.
    if (fileExistedAtNote === null) fileExistedAtNote = existsSync(doc);
    return { ok: true, result: { noted: true } };
  });
  const client = startMcpClient(home);
  try {
    await client.request("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "claude-code", version: "0" } });
    const res = await client.callTool("markie_write_md", { path: doc, content: "# Plan\n" });
    assert.equal(res.result.isError, undefined);
    const body = readFileSync(doc, "utf8");
    assert.equal(fileExistedAtNote, false);
    assert.equal(seen.length, 1);
    assert.equal(seen[0].method, "history_note_write");
    assert.deepEqual(seen[0].params, {
      path: doc,
      agent: "claude-code",
      sha256: createHash("sha256").update(body, "utf8").digest("hex"),
    });
    const res2 = await client.callTool("markie_write_document", { path: doc, content: "# Plan v2\n" });
    assert.equal(res2.result.isError, undefined);
    assert.equal(seen[1].method, "history_note_write");
  } finally {
    client.close();
    server.close();
    rmSync(home, { recursive: true, force: true });
  }
});

test("a write goes ahead when Markie is not running or does not answer", async () => {
  const { tellMarkie } = await import("./agent-client.mjs");
  assert.equal(await tellMarkie("history_note_write", {}, { find: async () => null }), null);
  assert.equal(
    await tellMarkie("history_note_write", {}, { find: async () => ({ socket: "/s", token: "t" }), call: async () => { throw new Error("gone"); } }),
    null
  );
});

// The guide tells an agent which files markie_cloud_sync takes. Two other places
// decide that for real: SYNCABLE in the desktop app (electron/agent-cloud.js),
// which the app checks again before it uploads anything, and the format guard on
// the cloud tools in markie-mcp.mjs, which refuses before the app is asked.
// Both have to accept every extension the guide lists, or an agent follows the
// guide and is turned away. This fails until the desktop change that adds .wd
// to both is on the branch, and it must not be weakened to wait for it.
test("every extension the guide lists for markie_cloud_sync passes SYNCABLE and the cloud-tool format guard", async () => {
  const require = createRequire(import.meta.url);
  const { SYNCABLE } = require("../electron/agent-cloud.js");
  const listed = /It syncs ((?:`\.[a-z]+`(?:, | and )?)+)/.exec(MARKDOWN_GUIDE);
  assert.ok(listed, "the guide no longer lists what markie_cloud_sync syncs");
  const exts = [...listed[1].matchAll(/`(\.[a-z]+)`/g)].map((m) => m[1]);
  assert.ok(exts.includes(".md") && exts.includes(".wd"), `the guide lists ${exts.join(" ")}`);

  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "mcpc-")));
  const { server, seen } = await fakeBridge(pjoin(home, ".markie"), () => ({ ok: true, result: { synced: true } }));
  const client = startMcpClient(home);
  try {
    await client.request("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "t", version: "0" } });
    mkdirSync(pjoin(home, "Documents", "Markie"), { recursive: true });
    for (const ext of exts) {
      assert.ok(SYNCABLE.test(`plan${ext}`), `the guide says markie_cloud_sync syncs ${ext}, but SYNCABLE in electron/agent-cloud.js refuses it`);
      const file = pjoin(home, "Documents", "Markie", `plan${ext}`);
      writeFileSync(file, "# Plan\n");
      const res = await client.callTool("markie_cloud_sync", { path: file });
      assert.equal(res.result.isError, undefined, `the guide says markie_cloud_sync syncs ${ext}, but markie-mcp.mjs refuses it: ${res.result.content?.[0]?.text}`);
    }
    assert.equal(seen.length, exts.length, "every listed extension should have reached the app");
  } finally {
    client.close();
    server.close();
    rmSync(home, { recursive: true, force: true });
  }
});

test("cloud_sync tells the app which agent asked, takes .wd, and only cloud_sync does", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "mcpw-")));
  const { server, seen } = await fakeBridge(pjoin(home, ".markie"), () => ({ ok: true, result: { synced: true } }));
  const client = startMcpClient(home);
  try {
    await client.request("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "Claude Code", version: "2" } });
    const wd = pjoin(home, "Documents", "Markie", "budget.wd");
    mkdirSync(pdirname(wd), { recursive: true });
    writeFileSync(wd, "<Counter />\n");
    assert.equal((await client.callTool("markie_cloud_sync", { path: wd })).result.isError, undefined);
    assert.deepEqual(seen[0].params, { path: wd, agent: "Claude Code" });
    // Status, public links and revokes are not creations: they carry no agent.
    await client.callTool("markie_cloud_status", { path: wd });
    assert.deepEqual(seen[1].params, { path: wd });
    // Other Markie formats stay fenced out of Cloud sync.
    const csv = pjoin(home, "Documents", "Markie", "t.csv");
    writeFileSync(csv, "a,b\n");
    const refused = await client.callTool("markie_cloud_sync", { path: csv });
    assert.equal(refused.result.isError, true);
    assert.equal(seen.length, 2);
  } finally {
    client.close();
    server.close();
    rmSync(home, { recursive: true, force: true });
  }
});

test("a client that sends no name is still synced, with no agent for the app to record", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "mcpn-")));
  const { server, seen } = await fakeBridge(pjoin(home, ".markie"), () => ({ ok: true, result: { synced: true } }));
  const client = startMcpClient(home);
  try {
    await client.request("initialize", { protocolVersion: "2024-11-05", capabilities: {} });
    const doc = pjoin(home, "Documents", "Markie", "plan.md");
    mkdirSync(pdirname(doc), { recursive: true });
    writeFileSync(doc, "# Plan\n");
    await client.callTool("markie_cloud_sync", { path: doc });
    assert.deepEqual(seen[0].params, { path: doc });
  } finally {
    client.close();
    server.close();
    rmSync(home, { recursive: true, force: true });
  }
});

test("the instructions tell agents to give the private link and make public ones only on request", () => {
  assert.match(INSTRUCTIONS, /markie_cloud_sync/);
  assert.match(INSTRUCTIONS, /privateLink/);
  assert.match(INSTRUCTIONS, /Only pass create: true when the user asked for a public link/);
});

// ---- comment tools ----

test("comment tools: four tools with the documented arguments", async () => {
  const { COMMENT_TOOLS } = await import("./comment-tools.mjs");
  const byName = Object.fromEntries(COMMENT_TOOLS.map((t) => [t.name, t]));
  assert.deepEqual(Object.keys(byName).sort(), [
    "markie_add_comment",
    "markie_list_comments",
    "markie_reply_comment",
    "markie_resolve_comment",
  ]);
  assert.deepEqual(byName.markie_list_comments.inputSchema.required, ["path"]);
  assert.equal(byName.markie_list_comments.inputSchema.properties.include_resolved.type, "boolean");
  assert.deepEqual(byName.markie_add_comment.inputSchema.required, ["path", "quote", "body"]);
  for (const key of ["occurrence", "prefix", "suffix"]) assert.ok(byName.markie_add_comment.inputSchema.properties[key], key);
  assert.deepEqual(byName.markie_reply_comment.inputSchema.required, ["path", "thread_id", "body"]);
  assert.deepEqual(byName.markie_resolve_comment.inputSchema.required, ["path", "thread_id"]);
  for (const tool of COMMENT_TOOLS) {
    assert.equal(tool.inputSchema.additionalProperties, false, tool.name);
    assert.ok(!tool.description.includes("—"), `${tool.name} has an em dash`);
  }
  assert.match(INSTRUCTIONS, /markie_add_comment/);
});

test("commentRequest fences the path like markie_read_md and names the agent", async () => {
  const { commentRequest } = await import("./comment-tools.mjs");
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  try {
    const doc = pjoin(home, "notes", "plan.md");
    mkdirSync(pdirname(doc), { recursive: true });
    writeFileSync(doc, "# Plan\n");
    const ctx = { home, env: {} };
    assert.deepEqual(commentRequest("markie_add_comment", { path: doc, quote: "Plan", body: "Why?" }, { ...ctx, agent: "Claude Code" }), {
      method: "comments_add",
      params: { path: doc, quote: "Plan", body: "Why?", agent: "Claude Code" },
    });
    assert.equal(commentRequest("markie_resolve_comment", { path: "~/notes/plan.md", thread_id: "t_1" }, ctx).params.agent, "Agent");
    assert.deepEqual(commentRequest("markie_list_comments", { path: doc }, ctx).params, { path: doc, include_resolved: false });
    // Refused before anything reaches the app.
    assert.throws(() => commentRequest("markie_list_comments", { path: "/etc/hosts.md" }, ctx), /home folder/);
    assert.throws(() => commentRequest("markie_list_comments", { path: pjoin(home, "a.txt") }, ctx), /markdown|\.md/i);
    mkdirSync(pjoin(home, "node_modules", "pkg"), { recursive: true });
    writeFileSync(pjoin(home, "node_modules", "pkg", "README.md"), "x");
    assert.throws(() => commentRequest("markie_list_comments", { path: pjoin(home, "node_modules", "pkg", "README.md") }, ctx), /excluded/);
    assert.throws(() => commentRequest("markie_add_comment", { path: doc, quote: " ", body: "x" }, ctx), /quote is required/);
    assert.throws(() => commentRequest("markie_reply_comment", { path: doc, body: "x" }, ctx), /thread_id is required/);
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("the MCP server lists the comment tools and refuses an unreadable path without asking the app", async () => {
  const home = realpathSync(mkdtempSync(pjoin(tmpdir(), "markie-home-")));
  const client = startMcpClient(home, { isolate: true });
  try {
    await client.request("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "markie-test", version: "0" } });
    const tools = (await client.request("tools/list")).result.tools.map((t) => t.name);
    for (const name of ["markie_list_comments", "markie_add_comment", "markie_reply_comment", "markie_resolve_comment"]) {
      assert.ok(tools.includes(name), name);
    }
    const res = await client.callTool("markie_add_comment", { path: "/etc/passwd.md", quote: "root", body: "x" });
    assert.equal(res.result.isError, true);
    assert.match(res.result.content[0].text, /home folder/);
  } finally {
    client.close();
    rmSync(home, { recursive: true, force: true });
  }
});

// ---- markie_check_wd (mcp/check-wd.mjs) ----
// src/lib/darkmown/check-wd-parity.test.ts holds this to what the app's preview does.

test("markie_check_wd reports a clean document as clean", async () => {
  const report = await checkDarkmown(":state n = 1\n\n{ n }\n", "/d/Counter.wd");
  assert.equal(report.ok, true);
  assert.equal(report.interactive, true);
  assert.match(report.summary, /Counter\.wd compiles, and everything in it runs/);
});

test("markie_check_wd names the real file and line for an error, not the compiler's path", async () => {
  const report = await checkDarkmown(":state\n", "/d/Broken.wd");
  assert.equal(report.ok, false);
  assert.match(report.errors[0], /WD201/);
  assert.match(report.errors[0], /Broken\.wd/);
  assert.doesNotMatch(report.errors[0], /site\/pages/);
  assert.match(report.summary, /stops with an error/);
});

test("markie_check_wd surfaces the compiler's warnings, so a typo is not clean", async () => {
  const report = await checkDarkmown(":state count = 1\n\n{ coutn }\n", "/d/Typo.wd");
  assert.equal(report.ok, false);
  assert.match(report.warnings[0], /Typo\.wd:3/);
  assert.match(report.warnings[0], /Did you mean "count"\?/);
  assert.match(report.summary, /1 thing\(s\) will not work/);

  const fetch = await checkDarkmown(':fetch u from "/api/{ userid }"\n', "/d/Fetch.wd");
  assert.ok(fetch.warnings.some((warning) => /no :state userid/.test(warning)));
  assert.ok(fetch.switchedOff.some((message) => /:fetch does not run/.test(message)));
});

test("markie_check_wd refuses what the preview refuses, before compiling", async () => {
  const report = await checkDarkmown("x".repeat(DARKMOWN_SOURCE_LIMIT + 1), "/d/Big.wd");
  assert.match(report.errors[0], /128,000 characters/);
});

test("markie_check_wd stops at the output limit the preview uses", async () => {
  const tags = Array.from({ length: 150 }, (_, index) => `t${index}`).join(", ");
  const source = `---\ntitle: T\ntags: [${tags}]\n---\n@loop meta.tags into a\n${"x".repeat(9_000)}\n@endloop\n`;
  const report = await checkDarkmown(source, "/d/Wide.wd");
  assert.match(report.errors[0], /more than an interactive preview can show/);
});

test("the MCP copy of the compiler is byte for byte the one the app runs", () => {
  const read = (relative) => readFileSync(fileURLToPath(new URL(relative, import.meta.url)), "utf8");
  assert.equal(read("./darkmown-compiler.mjs"), read("../src/lib/darkmown/vendor/compiler-browser.mjs"));
});
