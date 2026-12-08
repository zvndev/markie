// What an agent may ask the app to do with Markie Cloud, through the agent
// bridge: report a file's Cloud state, sync it, and make or revoke its public
// link. Every answer that names a document carries its private link, the
// server's /d/<id> page, which opens only for its owner and the people it is
// shared with.
//
// Two consent rules, both enforced here and not in the MCP server, which is
// only a messenger:
//   - Syncing a file to Cloud asks the user the first time, with an option to
//     always allow it. The answer is remembered in agent-permissions.json and
//     can be withdrawn in the Agents dialog.
//   - A public link is confirmed by the user every single time. Nothing about
//     "always allow" ever extends to making a document public.
//   - An invite, which shares a document with a person and sends them mail,
//     is confirmed by the user every single time too, for the same reason.
//
// Pure and dependency-injected so it is tested without Electron or a server.
"use strict";

const nodeFs = require("fs");
const nodePath = require("path");
const { docLinkOrigin } = require("./share-origin");

const SYNCABLE = /\.(md|markdown|mdx|txt|text|wd)$/i;
// The share dialog's address rule (src/components/share-dialog.tsx), and the
// two roles the server's share route takes. Never "owner".
const INVITE_EMAIL_RE = /^[^\s@,;]+@[^\s@,;]+\.[^\s@,;]+$/;
const INVITE_ROLES = ["viewer", "editor"];
const MAX_SYNC_BYTES = 10 * 1024 * 1024;

const AGENT_NAME_MAX = 64;
const DEFAULT_AGENT_NAME = "an agent";

// The name the server shows beside a document an agent made. It comes from the
// MCP client's own `initialize` message, so it is whatever the client chose to
// call itself: reduced here to one printable line of at most 64 characters, and
// "an agent" when nothing usable is left.
function sanitizeAgentName(raw) {
  if (typeof raw !== "string") return DEFAULT_AGENT_NAME;
  const line = raw.replace(/[\p{Cc}\p{Cf}\p{Cs}\p{Co}\p{Cn}\p{Zl}\p{Zp}]/gu, " ").replace(/\s+/g, " ").trim();
  const clipped = Array.from(line).slice(0, AGENT_NAME_MAX).join("").trim();
  return clipped || DEFAULT_AGENT_NAME;
}

// The same link the server hands an agent (server/src/doc-meta.ts
// privateLinkFor): markiedocs.com for Markie Cloud, a server's own origin
// otherwise.
function privateLinkFor(origin, cloudId) {
  return `${docLinkOrigin(origin)}/d/${encodeURIComponent(cloudId)}`;
}

// `[<file name>](<privateLink>)`, ready to paste into chat. The escaping is the
// one pinned in docs/mobile/AGENT-LINKS-CONTRACT.md, and the server must produce
// the same bytes: a run of line breaks in the name becomes one space, a
// backslash, bracket, angle bracket or backtick in it gets a backslash before
// it, and a parenthesis in the URL becomes %28 or %29 so it cannot close the
// link early.
function markdownLinkFor(name, privateLink) {
  if (!privateLink) return null;
  const text = String(name).replace(/[\r\n\u2028\u2029]+/g, " ").replace(/[\\[\]<>`]/g, "\\$&");
  const url = String(privateLink).replace(/\(/g, "%28").replace(/\)/g, "%29");
  return `[${text}](${url})`;
}

/**
 * @param {object} deps
 * @param {object} deps.registry       electron/registry.js
 * @param {object} deps.sync           electron/sync.js
 * @param {string} deps.home           the user's home directory
 * @param {() => boolean} deps.unlocked  false while a private build is locked
 * @param {(ask: {kind: "sync"|"public"|"invite", name: string, path: string, email?: string, role?: string}) => Promise<{allowed: boolean, always?: boolean}>} deps.confirm
 * @param {{get: () => {cloudSync?: string}, set: (next: object) => void}} deps.permissions
 * @param {() => void} [deps.libraryChanged]
 */
function createAgentCloud({ registry, sync, home, unlocked, confirm, permissions, libraryChanged = () => {}, fs = nodeFs }) {
  const realHome = (() => { try { return fs.realpathSync(home); } catch { return home; } })();

  function resolveDoc(raw) {
    if (typeof raw !== "string" || !raw.trim()) throw new Error("Give the absolute path of a file.");
    const expanded = raw.startsWith("~/") ? nodePath.join(home, raw.slice(2)) : raw;
    if (!nodePath.isAbsolute(expanded)) throw new Error("Give the absolute path of a file.");
    let real;
    try { real = fs.realpathSync(expanded); } catch { throw new Error(`No such file: ${expanded}`); }
    const rel = nodePath.relative(realHome, real);
    if (!rel || rel.startsWith("..") || nodePath.isAbsolute(rel)) throw new Error("Only files in your home folder can go to Markie Cloud.");
    if (!SYNCABLE.test(real)) throw new Error("Agents can sync Markdown, Darkmown and plain text files to Markie Cloud. Open other documents in Markie to share them.");
    const st = fs.statSync(real);
    if (!st.isFile()) throw new Error(`Not a file: ${real}`);
    return { path: real, name: nodePath.basename(real), size: st.size };
  }

  function requireUnlocked() {
    if (!unlocked()) throw new Error("Markie is locked. Sign in to Markie first.");
  }

  function describe(doc) {
    const row = registry.get(doc.path);
    const cloudId = row && row.cloud_doc_id ? row.cloud_doc_id : null;
    const server = cloudId ? sync.originOfRow(row) : null;
    const privateLink = cloudId ? privateLinkFor(server, cloudId) : null;
    return {
      path: doc.path,
      name: doc.name,
      synced: !!cloudId && (row.sync_state === "synced" || row.sync_state === "unpushed"),
      syncState: cloudId ? row.sync_state || "unknown" : "local",
      server,
      privateLink,
      markdownLink: markdownLinkFor(doc.name, privateLink),
      role: row && row.share_role ? row.share_role : null,
    };
  }

  function linkedRow(doc) {
    const row = registry.get(doc.path);
    if (!row || !row.cloud_doc_id) throw new Error(`${doc.name} is not in Markie Cloud yet. Sync it first.`);
    return row;
  }

  async function status({ path: p }) {
    requireUnlocked();
    return describe(resolveDoc(p));
  }

  async function syncDoc({ path: p, agent }) {
    requireUnlocked();
    const doc = resolveDoc(p);
    if (doc.size > MAX_SYNC_BYTES) throw new Error(`${doc.name} is too large to sync.`);
    if (permissions.get().cloudSync !== "always") {
      const answer = await confirm({ kind: "sync", name: doc.name, path: doc.path });
      if (!answer.allowed) throw new Error("The user declined to put this file in Markie Cloud.");
      if (answer.always) permissions.set({ ...permissions.get(), cloudSync: "always" });
    }
    const content = fs.readFileSync(doc.path, "utf8");
    const row = registry.get(doc.path);
    let res;
    if (row && row.cloud_doc_id) {
      res = await sync.push(doc.path, doc.name, content);
      if (res && res.skipped === "not synced") throw new Error(`${doc.name} has a sync conflict. Open it in Markie to resolve it.`);
    } else {
      registry.track(doc.path, doc.name, content);
      // Who made it is recorded once, on the PUT that creates the document. A
      // file already in Cloud takes the push above, which sends no origin.
      res = await sync.syncOn(doc.path, doc.name, content, undefined, undefined, { kind: "agent", agent: sanitizeAgentName(agent) });
    }
    libraryChanged();
    if (res && res.conflict) throw new Error(`${doc.name} changed in Markie Cloud and here. Open it in Markie to resolve it.`);
    if (res && res.skipped) throw new Error(res.skipped === "not signed in" ? "Sign in to Markie Cloud in the Markie app first." : `Not synced: ${res.skipped}.`);
    if (res && res.error) throw new Error(res.error);
    return describe(doc);
  }

  // A Live Doc (a .wd) is never public: the server refuses its public link
  // with live-doc-private (server/src/public-links.ts). Said before asking the
  // user, so nobody is asked to confirm something that cannot happen.
  const LIVE_DOC_PRIVATE = "Live Docs can't be public. Share it with people instead.";
  // A link an older or self-hosted server gave a Live Doc is reported as it
  // is, never hidden, with what to do about it.
  const LIVE_DOC_PUBLIC_LEFTOVER = "This Live Doc still has a public link, and anyone holding it can open it. Live Docs should be private: tell the user, and turn it off with markie_cloud_revoke_public_link if they agree. Do not share this link.";
  const isLiveDoc = (doc) => /\.wd$/i.test(doc.name);

  async function cloudApi(row, method, suffix) {
    const origin = sync.originOfRow(row);
    const res = await sync.withOrigin(origin, () => sync.api(method, `/api/docs/${encodeURIComponent(row.cloud_doc_id)}/public-link${suffix || ""}`));
    if (res.status === 401) throw new Error("Sign in to Markie Cloud in the Markie app first.");
    if (res.status === 403) throw new Error("Only the owner of this document can see or change its public link.");
    if (res.status === 409 && res.data && res.data.error === "live-doc-private") throw new Error(LIVE_DOC_PRIVATE);
    if (res.status < 200 || res.status >= 300) throw new Error(res.status === 0 ? "Markie Cloud could not be reached." : `Markie Cloud refused (${res.status}).`);
    return res.data || {};
  }

  async function publicLink({ path: p, create }) {
    requireUnlocked();
    const doc = resolveDoc(p);
    const row = linkedRow(doc);
    const current = await cloudApi(row, "GET");
    if (isLiveDoc(doc)) {
      if (current.url) return { ...describe(doc), publicLink: current.url, warning: LIVE_DOC_PUBLIC_LEFTOVER };
      if (create) throw new Error(LIVE_DOC_PRIVATE);
      return { ...describe(doc), publicLink: null };
    }
    if (current.url || !create) return { ...describe(doc), publicLink: current.url || null };
    const answer = await confirm({ kind: "public", name: doc.name, path: doc.path });
    if (!answer.allowed) throw new Error("The user declined to make a public link.");
    const made = await cloudApi(row, "POST");
    if (typeof made.url !== "string") throw new Error("Markie Cloud did not return a link.");
    return { ...describe(doc), publicLink: made.url };
  }

  async function revokePublicLink({ path: p }) {
    requireUnlocked();
    const doc = resolveDoc(p);
    await cloudApi(linkedRow(doc), "DELETE");
    return { ...describe(doc), publicLink: null };
  }

  // Shares the document with one person, through the same route as the
  // Share dialog (POST /api/docs/:id/shares). Never syncs: a file that is not
  // in Cloud yet is refused, and the agent is told to sync it first.
  async function invite({ path: p, email, role }) {
    requireUnlocked();
    const clean = typeof email === "string" ? email.trim().toLowerCase() : "";
    if (!clean || clean.length > 254 || !INVITE_EMAIL_RE.test(clean)) throw new Error("Give one email address, like name@example.com.");
    if (!INVITE_ROLES.includes(role)) throw new Error('role must be "viewer" (can read) or "editor" (can edit).');
    const doc = resolveDoc(p);
    const row = registry.get(doc.path);
    if (!row || !row.cloud_doc_id) throw new Error(`${doc.name} is not in Markie Cloud yet. Sync it first with markie_cloud_sync, then invite.`);
    const answer = await confirm({ kind: "invite", name: doc.name, path: doc.path, email: clean, role });
    if (!answer.allowed) throw new Error("The user declined to share this file.");
    const origin = sync.originOfRow(row);
    const res = await sync.withOrigin(origin, () => sync.api("POST", `/api/docs/${encodeURIComponent(row.cloud_doc_id)}/shares`, { email: clean, role }));
    const said = res.data && typeof res.data.error === "string" ? res.data.error : null;
    if (res.status === 401) throw new Error("Sign in to Markie Cloud in the Markie app first.");
    if (res.status === 403) throw new Error("Only the owner of this document can share it.");
    if (res.status === 400 && said === "That's you") throw new Error("That is the user's own address. They already have this document.");
    if (res.status === 429) throw new Error(said || "Too many invitations right now. Try again later.");
    if (res.status < 200 || res.status >= 300) throw new Error(res.status === 0 ? "Markie Cloud could not be reached." : `Markie Cloud refused (${res.status}).`);
    const status = res.data && ["member", "invited", "requested"].includes(res.data.status) ? res.data.status : null;
    if (!status) throw new Error("Markie Cloud did not say whether the invite went out.");
    return { ...describe(doc), invited: { email: clean, role, status } };
  }

  return {
    handlers: {
      cloud_status: status,
      cloud_sync: syncDoc,
      cloud_public_link: publicLink,
      cloud_revoke_public_link: revokePublicLink,
      cloud_invite: invite,
    },
    privateLinkFor,
  };
}

module.exports = { createAgentCloud, privateLinkFor, markdownLinkFor, sanitizeAgentName, SYNCABLE };
