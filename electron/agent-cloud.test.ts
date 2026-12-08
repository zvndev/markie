import { describe, expect, it, vi } from "vitest";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
const { createAgentCloud, markdownLinkFor, sanitizeAgentName, SYNCABLE } = require("./agent-cloud.js");

const ORIGIN = "https://api.markiedocs.com";
// Markie Cloud's documents are read on markiedocs.com, so the links name it.
const DOCS = "https://markiedocs.com";

function setup({ perms = {} as { cloudSync?: string }, answers = [] as Array<{ allowed: boolean; always?: boolean }>, unlocked = true, api = vi.fn() } = {}) {
  const home = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "markie-agent-cloud-")));
  const rows = new Map<string, Record<string, unknown>>();
  const registry = {
    get: (p: string) => rows.get(p) ?? null,
    track: vi.fn((p: string, name: string) => { rows.set(p, { ...(rows.get(p) ?? {}), path: p, name }); }),
  };
  const sync = {
    originOfRow: () => ORIGIN,
    withOrigin: (_o: string, fn: () => unknown) => fn(),
    api,
    syncOn: vi.fn(async (p: string): Promise<Record<string, unknown>> => { rows.set(p, { ...rows.get(p), cloud_doc_id: "doc-1", sync_state: "synced" }); return { ok: true, version: 1 }; }),
    push: vi.fn(async () => ({ ok: true, version: 2 })),
  };
  let stored = { ...perms };
  const permissions = { get: () => stored, set: vi.fn((next: typeof stored) => { stored = next; }) };
  const confirm = vi.fn(async () => answers.shift() ?? { allowed: false });
  const libraryChanged = vi.fn();
  const cloud = createAgentCloud({ registry, sync, home, unlocked: () => unlocked, confirm, permissions, libraryChanged });
  const file = (name: string, body = "# Hi\n") => { const p = path.join(home, name); fs.mkdirSync(path.dirname(p), { recursive: true }); fs.writeFileSync(p, body); return p; };
  return { cloud: cloud.handlers, rows, registry, sync, permissions, confirm, libraryChanged, file, home };
}

describe("agent cloud: syncing", () => {
  it("asks the first time, syncs, and returns the private link", async () => {
    const t = setup({ answers: [{ allowed: true }] });
    const p = t.file("Documents/Markie/plan.md");
    const res = await t.cloud.cloud_sync({ path: p });
    expect(t.confirm).toHaveBeenCalledWith({ kind: "sync", name: "plan.md", path: p });
    expect(t.registry.track).toHaveBeenCalledWith(p, "plan.md", "# Hi\n");
    expect(res).toMatchObject({ synced: true, privateLink: `${DOCS}/d/doc-1`, server: ORIGIN });
    expect(t.libraryChanged).toHaveBeenCalled();
    expect(t.permissions.set).not.toHaveBeenCalled();
  });

  it("remembers 'always allow' and stops asking", async () => {
    const t = setup({ answers: [{ allowed: true, always: true }] });
    await t.cloud.cloud_sync({ path: t.file("a.md") });
    await t.cloud.cloud_sync({ path: t.file("b.md") });
    expect(t.confirm).toHaveBeenCalledTimes(1);
    expect(t.permissions.get().cloudSync).toBe("always");
  });

  it("uploads nothing when the user declines", async () => {
    const t = setup({ answers: [{ allowed: false }] });
    await expect(t.cloud.cloud_sync({ path: t.file("a.md") })).rejects.toThrow("declined");
    expect(t.sync.syncOn).not.toHaveBeenCalled();
    expect(t.registry.track).not.toHaveBeenCalled();
  });

  it("pushes the latest text of a file already in Cloud", async () => {
    const t = setup({ perms: { cloudSync: "always" } });
    const p = t.file("a.md", "new text");
    t.rows.set(p, { cloud_doc_id: "doc-9", sync_state: "synced" });
    const res = await t.cloud.cloud_sync({ path: p });
    expect(t.sync.push).toHaveBeenCalledWith(p, "a.md", "new text");
    expect(t.sync.syncOn).not.toHaveBeenCalled();
    expect(res.privateLink).toBe(`${DOCS}/d/doc-9`);
  });

  it("says to sign in when Cloud has no session", async () => {
    const t = setup({ perms: { cloudSync: "always" } });
    t.sync.syncOn.mockResolvedValueOnce({ error: "Sign in to Markie Cloud to sync this file." });
    await expect(t.cloud.cloud_sync({ path: t.file("a.md") })).rejects.toThrow("Sign in to Markie Cloud");
  });

  it("refuses files outside home, other formats, missing files, and a locked build", async () => {
    const t = setup({ perms: { cloudSync: "always" } });
    await expect(t.cloud.cloud_sync({ path: "/etc/hosts" })).rejects.toThrow();
    await expect(t.cloud.cloud_sync({ path: t.file("notes.docx", "x") })).rejects.toThrow("Markdown, Darkmown and plain text");
    await expect(t.cloud.cloud_sync({ path: path.join(t.home, "nope.md") })).rejects.toThrow("No such file");
    await expect(t.cloud.cloud_sync({ path: "relative.md" })).rejects.toThrow("absolute path");
    const outside = fs.mkdtempSync(path.join(os.tmpdir(), "markie-outside-"));
    fs.writeFileSync(path.join(outside, "x.md"), "x");
    fs.symlinkSync(path.join(outside, "x.md"), path.join(t.home, "link.md"));
    await expect(t.cloud.cloud_sync({ path: path.join(t.home, "link.md") })).rejects.toThrow("home folder");
    const locked = setup({ unlocked: false, perms: { cloudSync: "always" } });
    await expect(locked.cloud.cloud_sync({ path: locked.file("a.md") })).rejects.toThrow("locked");
    expect(t.sync.syncOn).not.toHaveBeenCalled();
  });
});

describe("agent cloud: Darkmown", () => {
  it("syncs a .wd file like any other, with the same consent", async () => {
    const t = setup({ answers: [{ allowed: true }] });
    const p = t.file("Documents/Markie/budget.wd", "<Counter />\n");
    const res = await t.cloud.cloud_sync({ path: p });
    expect(t.confirm).toHaveBeenCalledWith({ kind: "sync", name: "budget.wd", path: p });
    expect(t.registry.track).toHaveBeenCalledWith(p, "budget.wd", "<Counter />\n");
    expect(res).toMatchObject({ synced: true, name: "budget.wd", privateLink: `${DOCS}/d/doc-1` });
  });

  it("asks before the first .wd upload and uploads nothing when declined", async () => {
    const t = setup({ answers: [{ allowed: false }] });
    await expect(t.cloud.cloud_sync({ path: t.file("a.wd") })).rejects.toThrow("declined");
    expect(t.sync.syncOn).not.toHaveBeenCalled();
  });

  it("accepts .wd in any case and still refuses lookalikes", () => {
    for (const name of ["a.wd", "A.WD", "notes.md", "t.txt"]) expect(SYNCABLE.test(name), name).toBe(true);
    for (const name of ["a.wdx", "wd", "a.wd.html", "a.docx", "a.csv"]) expect(SYNCABLE.test(name), name).toBe(false);
  });
});

describe("agent cloud: origin", () => {
  const syncOnArgs = (t: ReturnType<typeof setup>) => t.sync.syncOn.mock.calls[0] as unknown[];

  it("sends the agent's name on the call that creates the document", async () => {
    const t = setup({ perms: { cloudSync: "always" } });
    const p = t.file("a.md");
    await t.cloud.cloud_sync({ path: p, agent: "Claude Code" });
    expect(syncOnArgs(t)).toEqual([p, "a.md", "# Hi\n", undefined, undefined, { kind: "agent", agent: "Claude Code" }]);
  });

  it("falls back to 'an agent' when the client gave no usable name", async () => {
    for (const agent of [undefined, null, 5, "", "   ", "\u0000\u200b\n"]) {
      const t = setup({ perms: { cloudSync: "always" } });
      await t.cloud.cloud_sync({ path: t.file("a.md"), agent });
      expect(syncOnArgs(t)[5], String(agent)).toEqual({ kind: "agent", agent: "an agent" });
    }
  });

  it("sends nothing about origin when the file is already in Cloud", async () => {
    const t = setup({ perms: { cloudSync: "always" } });
    const p = t.file("a.md");
    t.rows.set(p, { cloud_doc_id: "doc-9", sync_state: "synced" });
    await t.cloud.cloud_sync({ path: p, agent: "Claude Code" });
    expect(t.sync.syncOn).not.toHaveBeenCalled();
    expect(t.sync.push).toHaveBeenCalledWith(p, "a.md", "# Hi\n");
  });

  it("sanitizes the name: one printable line, 64 characters at most", () => {
    expect(sanitizeAgentName("Claude Code")).toBe("Claude Code");
    expect(sanitizeAgentName("  claude\u0000-code\r\n\t(vs   code)  ")).toBe("claude -code (vs code)");
    expect(sanitizeAgentName("a\u202eb\u200bc")).toBe("a b c");
    expect(sanitizeAgentName("x".repeat(200))).toBe("x".repeat(64));
    const emoji = sanitizeAgentName("\u{1F600}".repeat(100));
    expect(Array.from(emoji)).toHaveLength(64);
    expect(emoji.includes("\ufffd")).toBe(false);
    expect(sanitizeAgentName("  " + "y".repeat(63) + " z")).toBe("y".repeat(63));
    expect(sanitizeAgentName({} as never)).toBe("an agent");
  });
});

describe("agent cloud: markdownLink", () => {
  it("is [name](privateLink) after a sync", async () => {
    const t = setup({ perms: { cloudSync: "always" } });
    const res = await t.cloud.cloud_sync({ path: t.file("plan.md") });
    expect(res.privateLink).toBe(`${DOCS}/d/doc-1`);
    expect(res.markdownLink).toBe(`[plan.md](${DOCS}/d/doc-1)`);
  });

  it("is on cloud_status too, and null with the privateLink when the file is local", async () => {
    const t = setup();
    const p = t.file("a.wd");
    expect(await t.cloud.cloud_status({ path: p })).toMatchObject({ privateLink: null, markdownLink: null });
    t.rows.set(p, { cloud_doc_id: "d 2", sync_state: "synced" });
    expect((await t.cloud.cloud_status({ path: p })).markdownLink).toBe(`[a.wd](${DOCS}/d/d%202)`);
  });

  it("keeps a bracket in the file name from ending the link text", () => {
    expect(markdownLinkFor("a [draft] b.md", "https://x/d/1")).toBe("[a \\[draft\\] b.md](https://x/d/1)");
    expect(markdownLinkFor("a.md", null)).toBeNull();
  });

  // The contract's exact rule, which the server must match byte for byte.
  describe("escaping, as pinned in the contract", () => {
    const URL = "https://x/d/1";
    it("escapes a backslash, so it cannot escape the next character", () => {
      expect(markdownLinkFor("a\\b.md", URL)).toBe("[a\\\\b.md](https://x/d/1)");
      expect(markdownLinkFor("end\\", URL)).toBe("[end\\\\](https://x/d/1)");
    });
    it("escapes angle brackets and the backtick", () => {
      expect(markdownLinkFor("<b>x</b>`y`.md", URL)).toBe("[\\<b\\>x\\</b\\>\\`y\\`.md](https://x/d/1)");
    });
    it("escapes square brackets", () => {
      expect(markdownLinkFor("[a]", URL)).toBe("[\\[a\\]](https://x/d/1)");
    });
    it("turns each run of CR, LF, U+2028 and U+2029 into one space", () => {
      expect(markdownLinkFor("a\nb\r\nc\u2028\u2029d\n\n\n\re.md", URL)).toBe("[a b c d e.md](https://x/d/1)");
    });
    it("encodes parentheses in the URL, and leaves them alone in the name", () => {
      expect(markdownLinkFor("plan (v2).md", "https://x/d/a(b)c")).toBe("[plan (v2).md](https://x/d/a%28b%29c)");
    });
    it("does not escape the characters the rule leaves out", () => {
      expect(markdownLinkFor("*a* _b_ #c !d | e.md", URL)).toBe("[*a* _b_ #c !d | e.md](https://x/d/1)");
    });
  });
});

describe("agent cloud: status", () => {
  it("reports a local file without a link and a synced one with it", async () => {
    const t = setup();
    const p = t.file("a.md");
    expect(await t.cloud.cloud_status({ path: p })).toMatchObject({ synced: false, syncState: "local", privateLink: null });
    t.rows.set(p, { cloud_doc_id: "d 2", sync_state: "synced" });
    expect((await t.cloud.cloud_status({ path: p })).privateLink).toBe(`${DOCS}/d/d%202`);
    expect(t.confirm).not.toHaveBeenCalled();
  });
});

describe("agent cloud: public links", () => {
  it("returns an existing public link without asking", async () => {
    const api = vi.fn(async () => ({ status: 200, data: { url: "https://markiedocs.com/s/tok" } }));
    const t = setup({ api });
    const p = t.file("a.md");
    t.rows.set(p, { cloud_doc_id: "doc-1", sync_state: "synced" });
    expect((await t.cloud.cloud_public_link({ path: p, create: true })).publicLink).toBe("https://markiedocs.com/s/tok");
    expect(api).toHaveBeenCalledTimes(1);
    expect(t.confirm).not.toHaveBeenCalled();
  });

  it("makes one only when asked to and confirmed, even with 'always allow' on", async () => {
    const api = vi.fn(async (method: string) => (method === "GET" ? { status: 200, data: { url: null } } : { status: 200, data: { url: "https://markiedocs.com/s/new" } }));
    const t = setup({ api, perms: { cloudSync: "always" }, answers: [{ allowed: false }, { allowed: true }] });
    const p = t.file("a.md");
    t.rows.set(p, { cloud_doc_id: "doc-1", sync_state: "synced" });
    expect((await t.cloud.cloud_public_link({ path: p })).publicLink).toBeNull();
    expect(t.confirm).not.toHaveBeenCalled();
    await expect(t.cloud.cloud_public_link({ path: p, create: true })).rejects.toThrow("declined");
    expect(api).not.toHaveBeenCalledWith("POST", expect.anything());
    expect((await t.cloud.cloud_public_link({ path: p, create: true })).publicLink).toBe("https://markiedocs.com/s/new");
    expect(t.confirm).toHaveBeenLastCalledWith({ kind: "public", name: "a.md", path: p });
    expect(api).toHaveBeenCalledWith("POST", "/api/docs/doc-1/public-link");
  });

  it("never makes a public link for a .wd, and never asks the user to confirm one", async () => {
    const api = vi.fn(async (method: string) => (method === "GET" ? { status: 200, data: { url: null } } : { status: 200, data: { url: "https://markiedocs.com/s/wd1" } }));
    const t = setup({ api, perms: { cloudSync: "always" }, answers: [{ allowed: true, always: true }] });
    const p = t.file("Plan.wd", "<Counter />\n");
    t.rows.set(p, { cloud_doc_id: "doc-1", sync_state: "synced" });
    await expect(t.cloud.cloud_public_link({ path: p, create: true })).rejects.toThrow("Live Docs can't be public. Share it with people instead.");
    expect((await t.cloud.cloud_public_link({ path: p })).publicLink).toBeNull();
    expect(t.confirm).not.toHaveBeenCalled();
    expect(api).not.toHaveBeenCalledWith("POST", expect.anything());
  });

  it("reports a .wd's leftover public link as it is, with a warning, and can turn it off", async () => {
    const api = vi.fn(async (method: string) => (method === "GET" ? { status: 200, data: { url: "https://old.example/s/wd" } } : { status: 200, data: { ok: true } }));
    const t = setup({ api });
    const p = t.file("Plan.wd", "<Counter />\n");
    t.rows.set(p, { cloud_doc_id: "doc-1", sync_state: "synced" });
    for (const create of [false, true]) {
      const answer = await t.cloud.cloud_public_link({ path: p, create });
      expect(answer.publicLink).toBe("https://old.example/s/wd");
      expect(answer.warning).toMatch(/still has a public link.*Live Docs should be private/);
    }
    expect(t.confirm).not.toHaveBeenCalled();
    expect((await t.cloud.cloud_revoke_public_link({ path: p })).publicLink).toBeNull();
    expect(api).toHaveBeenCalledWith("DELETE", "/api/docs/doc-1/public-link");
  });

  it("explains the server's refusal of a Live Doc public link", async () => {
    const api = vi.fn(async (method: string) => (method === "GET" ? { status: 200, data: { url: null } } : { status: 409, data: { error: "live-doc-private", message: "x" } }));
    const t = setup({ api, answers: [{ allowed: true }] });
    const p = t.file("a.md");
    t.rows.set(p, { cloud_doc_id: "doc-1", sync_state: "synced" });
    await expect(t.cloud.cloud_public_link({ path: p, create: true })).rejects.toThrow("Live Docs can't be public");
  });

  it("needs the file in Cloud first, and revokes without asking", async () => {
    const api = vi.fn(async () => ({ status: 200, data: { ok: true } }));
    const t = setup({ api });
    const p = t.file("a.md");
    await expect(t.cloud.cloud_public_link({ path: p, create: true })).rejects.toThrow("Sync it first");
    t.rows.set(p, { cloud_doc_id: "doc-1", sync_state: "synced" });
    expect((await t.cloud.cloud_revoke_public_link({ path: p })).publicLink).toBeNull();
    expect(api).toHaveBeenCalledWith("DELETE", "/api/docs/doc-1/public-link");
    expect(t.confirm).not.toHaveBeenCalled();
  });

  it("explains a refusal from the server", async () => {
    const t = setup({ api: vi.fn(async () => ({ status: 403, data: null })) });
    const p = t.file("a.md");
    t.rows.set(p, { cloud_doc_id: "doc-1", sync_state: "synced" });
    await expect(t.cloud.cloud_public_link({ path: p, create: true })).rejects.toThrow("Only the owner");
  });
});

describe("agent cloud: invites", () => {
  const SIM = "success@simulator.amazonses.com";
  const synced = (t: ReturnType<typeof setup>, name = "a.md") => {
    const p = t.file(name);
    t.rows.set(p, { cloud_doc_id: "doc-1", sync_state: "synced" });
    return p;
  };

  it("asks the user, then shares through the Share dialog's route", async () => {
    const api = vi.fn(async () => ({ status: 200, data: { ok: true, status: "invited", email: SIM, role: "editor" } }));
    const t = setup({ api, answers: [{ allowed: true }] });
    const p = synced(t);
    const res = await t.cloud.cloud_invite({ path: p, email: `  ${SIM.toUpperCase()} `, role: "editor" });
    expect(t.confirm).toHaveBeenCalledWith({ kind: "invite", name: "a.md", path: p, email: SIM, role: "editor" });
    expect(api).toHaveBeenCalledWith("POST", "/api/docs/doc-1/shares", { email: SIM, role: "editor" });
    expect(res).toMatchObject({ privateLink: `${DOCS}/d/doc-1`, invited: { email: SIM, role: "editor", status: "invited" } });
  });

  it("asks every time, even with 'always allow' on, and sends nothing when declined", async () => {
    const api = vi.fn(async () => ({ status: 200, data: { ok: true, status: "member" } }));
    const t = setup({ api, perms: { cloudSync: "always" }, answers: [{ allowed: false }, { allowed: true, always: true }, { allowed: false }] });
    const p = synced(t);
    await expect(t.cloud.cloud_invite({ path: p, email: SIM, role: "viewer" })).rejects.toThrow("The user declined to share this file.");
    expect(api).not.toHaveBeenCalled();
    expect((await t.cloud.cloud_invite({ path: p, email: SIM, role: "viewer" })).invited.status).toBe("member");
    await expect(t.cloud.cloud_invite({ path: p, email: SIM, role: "viewer" })).rejects.toThrow("declined");
    expect(t.confirm).toHaveBeenCalledTimes(3);
    expect(api).toHaveBeenCalledTimes(1);
  });

  it("refuses a file that is not in Cloud yet, says to sync it, and never syncs", async () => {
    const api = vi.fn();
    const t = setup({ api, perms: { cloudSync: "always" }, answers: [{ allowed: true }] });
    await expect(t.cloud.cloud_invite({ path: t.file("a.md"), email: SIM, role: "viewer" })).rejects.toThrow(
      "a.md is not in Markie Cloud yet. Sync it first with markie_cloud_sync, then invite."
    );
    expect(t.sync.syncOn).not.toHaveBeenCalled();
    expect(t.sync.push).not.toHaveBeenCalled();
    expect(t.confirm).not.toHaveBeenCalled();
    expect(api).not.toHaveBeenCalled();
  });

  it("refuses a bad address or a role other than viewer and editor before asking anyone", async () => {
    const api = vi.fn();
    const t = setup({ api, answers: [{ allowed: true }] });
    const p = synced(t);
    for (const email of [undefined, "", "not-an-email", "a@b", "a b@example.com", `${SIM},other@simulator.amazonses.com`, `${"x".repeat(250)}@a.co`]) {
      await expect(t.cloud.cloud_invite({ path: p, email, role: "viewer" }), String(email)).rejects.toThrow("Give one email address");
    }
    for (const role of [undefined, "owner", "Editor", "admin", ""]) {
      await expect(t.cloud.cloud_invite({ path: p, email: SIM, role }), String(role)).rejects.toThrow('role must be "viewer"');
    }
    expect(t.confirm).not.toHaveBeenCalled();
    expect(api).not.toHaveBeenCalled();
  });

  it("explains the server's refusals", async () => {
    const cases: Array<[{ status: number; data: unknown }, string]> = [
      [{ status: 401, data: null }, "Sign in to Markie Cloud"],
      [{ status: 403, data: { error: "forbidden" } }, "Only the owner of this document can share it."],
      [{ status: 400, data: { error: "That's you" } }, "the user's own address"],
      [{ status: 429, data: { error: "Too many invitations right now. Try again later." } }, "Too many invitations"],
      [{ status: 0, data: null }, "could not be reached"],
      [{ status: 500, data: null }, "refused (500)"],
      [{ status: 200, data: { ok: true } }, "did not say"],
    ];
    for (const [answer, message] of cases) {
      const t = setup({ api: vi.fn(async () => answer), answers: [{ allowed: true }] });
      await expect(t.cloud.cloud_invite({ path: synced(t), email: SIM, role: "viewer" }), message).rejects.toThrow(message);
    }
  });

  it("works for a Live Doc, which is shared with people rather than made public", async () => {
    const api = vi.fn(async () => ({ status: 200, data: { ok: true, status: "requested" } }));
    const t = setup({ api, answers: [{ allowed: true }] });
    const res = await t.cloud.cloud_invite({ path: synced(t, "Plan.wd"), email: SIM, role: "editor" });
    expect(res.invited.status).toBe("requested");
  });

  it("refuses a locked build and files outside home", async () => {
    const locked = setup({ unlocked: false, answers: [{ allowed: true }] });
    await expect(locked.cloud.cloud_invite({ path: synced(locked), email: SIM, role: "viewer" })).rejects.toThrow("locked");
    const t = setup({ answers: [{ allowed: true }] });
    await expect(t.cloud.cloud_invite({ path: "/etc/hosts", email: SIM, role: "viewer" })).rejects.toThrow();
    expect(t.confirm).not.toHaveBeenCalled();
  });
});
