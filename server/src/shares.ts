import { Hono } from "hono";
import { openDatabase } from "./db.ts";
import { auth } from "./auth.ts";
import { accountIdentitiesEnabled } from "./account-context.ts";
import { sendEmail } from "./email.ts";
import { createPendingShareStore } from "./pending.ts";
export { configureShareIdentities } from "./pending.ts";
import {
  LIVE_DOC_PRIVATE,
  createOrGetPublicLink,
  getPublicLinkToken,
  revokePublicLink,
  rotatePublicLink,
} from "./public-links.ts";
import { recheckLiveDocChannels } from "./live-docs-channels.ts";
import { primaryDownloadCta } from "./downloads.ts";
import { deployment } from "./deployment.ts";
import { brandEmailLogoUrl } from "./brand.ts";
import { disconnectUser } from "./collab.ts";
import { newLinkToken } from "./link-token.ts";
import { createInviteLimiter, plainEmailText } from "./invite-guard.ts";
import {
  acceptedSenderSql,
  docRequestedSql,
  ensureSharePeopleSchema,
  RequestLimitError,
  removeDocRequests,
  senderState,
  waitingOn,
} from "./share-people-store.ts";

const db = openDatabase();
const inviteLimiter = createInviteLimiter();
/**
 * The same per-inviter, per-recipient invitation budget, for the document
 * platform's member route (index.ts), so adding someone to a file counts
 * against it exactly as sharing a Markdown document does.
 */
export function takeInviteAllowance(inviterId: string, recipient: string) {
  return inviteLimiter.take(inviterId, recipient);
}

/** Test seam: suites that invite more than a day's worth start each test clean. */
export function resetInviteLimitsForTests(): void {
  inviteLimiter.reset();
}
const pendingStore = createPendingShareStore(db);
const { addPending, listPendingForDoc, removePending } = pendingStore;

// Share emails use the stable release-manifest domain and versionless download
// routes on the official deployment, and the server's own origin elsewhere,
// with "Get Markie" still pointing at the official download page.
const MARKIE_SITE = deployment().siteUrl;
const DOWNLOAD_SITE = deployment().downloadSiteUrl;
// Links to a hosted document (an invite's /d/ link, a public /s/ link) go to
// the docs host when MARKIE_DOCS_ORIGIN names one, and stay on the site above
// when it does not.
const DOCS_BASE = deployment().docsOrigin ?? MARKIE_SITE;

const escapeHtml = (s: string) =>
  s.replace(/[&<>"]/g, (ch) =>
    ch === "&" ? "&amp;" : ch === "<" ? "&lt;" : ch === ">" ? "&gt;" : "&quot;"
  );

// The logo in an invite email: a PNG on this server (brand.ts), since mail
// clients draw no inline SVG. Its alt text stands in when images are off.
const EMAIL_LOGO = `<img src="${escapeHtml(brandEmailLogoUrl(deployment().origin))}" width="120" height="52" alt="Markie" style="display:block;border:0;outline:none;text-decoration:none">`;

db.exec(`
  CREATE TABLE IF NOT EXISTS shares (
    doc_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('viewer','editor')),
    invited_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (doc_id, user_id)
  );
`);

// `shares` predates per-recipient links, so the column is added in place.
// Checked through PRAGMA rather than by swallowing a duplicate-column error,
// so a genuine migration failure still surfaces instead of being hidden.
const shareColumns = db.prepare("PRAGMA table_info(shares)").all() as Array<{
  name: string;
}>;
if (!shareColumns.some((c) => c.name === "token")) {
  db.exec("ALTER TABLE shares ADD COLUMN token TEXT");
}
db.exec("CREATE INDEX IF NOT EXISTS idx_shares_token ON shares(token)");
// Accepted senders (share-people-store.ts). After the shares table, because
// its one-time backfill reads the shares that exist today.
ensureSharePeopleSchema(db);

// True when the share's recipient has accepted the document's owner. A share
// from someone the recipient has not accepted is a request, kept in
// share_requests and never in `shares` (share-people-store.ts), so this is
// defense in depth: every query below that reads `shares` for a recipient
// still carries it, and a row that got there without an accept grants
// nothing.
const ACCEPTED = acceptedSenderSql("s.user_id", "d.owner_id");

// The link token for one member of one document, minted on first use. Kept on
// the share row so that deleting the row deletes the link.
export function ensureShareToken(docId: string, userId: string): string {
  const row = db
    .prepare("SELECT token FROM shares WHERE doc_id = ? AND user_id = ?")
    .get(docId, userId) as { token: string | null } | undefined;
  if (row?.token) return row.token;
  const token = newLinkToken();
  db.prepare(
    "UPDATE shares SET token = ? WHERE doc_id = ? AND user_id = ?"
  ).run(token, docId, userId);
  return token;
}

// Who a link token belongs to. Deliberately says nothing about whether they
// may read the document: the caller re-derives that from accessLevel, so a
// token that outlives someone's access resolves to a person who now fails the
// check rather than to a document.
//
// A share that is still a request has no member behind its token at all: the
// recipient has not accepted the sender, so nothing about the document is
// theirs yet, its link included.
export function memberForToken(
  token: string
): { docId: string; userId: string } | null {
  if (!token) return null;
  const row = db
    .prepare("SELECT doc_id, user_id FROM shares WHERE token = ?")
    .get(token) as { doc_id: string; user_id: string } | undefined;
  const member = row ? { docId: row.doc_id, userId: row.user_id } : pendingStore.memberForInviteToken(token);
  return member && isAcceptedShare(member.docId, member.userId) ? member : null;
}

// The share row exists and its recipient accepted the document's owner,
// whether or not the document has since been deleted.
function isAcceptedShare(docId: string, userId: string): boolean {
  return !!db
    .prepare(
      `SELECT 1 FROM shares s JOIN docs d ON d.id = s.doc_id
       WHERE s.doc_id = ? AND s.user_id = ? AND ${ACCEPTED}`
    )
    .get(docId, userId);
}

async function requireUser(c: { req: { raw: Request } }) {
  const session = await auth.api.getSession({ headers: c.req.raw.headers });
  return session?.user ?? null;
}

export type ShareAccessLevel = "owner" | "editor" | "viewer" | null;

export function getShare(docId: string, userId: string) {
  return db
    .prepare(
      `SELECT s.role
       FROM shares s
       JOIN docs d ON d.id = s.doc_id
       WHERE s.doc_id = ? AND s.user_id = ? AND d.deleted_at IS NULL AND ${ACCEPTED}`
    )
    .get(docId, userId) as { role: "viewer" | "editor" } | undefined;
}

export function isOwner(docId: string, userId: string): boolean {
  const row = db
    // The covering index (docs.ts): deleted_at sits after content in the
    // row, so reading the row would walk a large document's text to reach it.
    .prepare("SELECT owner_id FROM docs INDEXED BY idx_docs_access WHERE id = ? AND deleted_at IS NULL")
    .get(docId) as { owner_id: string } | undefined;
  return row?.owner_id === userId;
}

// owner > editor > viewer > null
export function accessLevel(
  docId: string,
  userId: string
): ShareAccessLevel {
  if (isOwner(docId, userId)) return "owner";
  return getShare(docId, userId)?.role ?? null;
}

export function canReadLevel(level: ShareAccessLevel): boolean {
  return level !== null;
}

// The hosted page and its credentialed API read arrive on different hosts.
// Either may be the first request with the reader's verified session. Only
// the canonical account's current grant counts, never the emailed token.
export function accessOnOpen(docId: string, user: { id: string; email: string; emailVerified: boolean }): ShareAccessLevel {
  const level = accessLevel(docId, user.id);
  if (canReadLevel(level) || !user.email || !user.emailVerified) return level;
  // A failed proof lookup is a server error, not an account mismatch.
  return pendingStore.claimOnOpen(docId, user.email, user.id) ? accessLevel(docId, user.id) : level;
}

export function canEditLevel(level: ShareAccessLevel): boolean {
  return level === "owner" || level === "editor";
}

// Anyone with access to the doc may comment, viewers included. Resolving a
// thread and deleting somebody else's comment stay at editor/owner.
export function canCommentLevel(level: ShareAccessLevel): boolean {
  return level !== null;
}

export function canManageLevel(level: ShareAccessLevel): boolean {
  return level === "owner";
}

export function shareAccessSummary(docId: string, userId: string) {
  const level = accessLevel(docId, userId);
  return {
    role: level,
    canRead: canReadLevel(level),
    canEdit: canEditLevel(level),
    canManage: canManageLevel(level),
  };
}

export function sharedDocsFor(userId: string) {
  return db
    .prepare(
      `SELECT d.id, d.name, d.version, d.hash, d.created_at, d.updated_at, s.role,
              COALESCE(NULLIF(inviter.name, ''), inviter.email) AS shared_by
       FROM shares s
       JOIN docs d ON d.id = s.doc_id
       LEFT JOIN user inviter ON inviter.id = s.invited_by
       WHERE s.user_id = ? AND d.deleted_at IS NULL AND ${ACCEPTED}
       ORDER BY d.updated_at DESC`
    )
    .all(userId) as Array<{
    id: string;
    name: string;
    version: number;
    hash: string;
    created_at: string | null;
    updated_at: string;
    role: string;
    shared_by: string | null;
  }>;
}

// Owned, non-deleted docs anybody else can reach: a member, an invite still
// waiting for an address to become an account, or a live public link. The
// listing reports this per document, because the desktop client decides from
// it what a document's references are allowed to pull off this machine. An
// owned document nobody else can reach is the only place a reference outside
// the document's own folder still travels; the moment somebody else can read
// the document, whoever wrote the reference stops being certainly its owner.
//
// A document an agent token created counts too, shared or not
// (docs/mobile/AGENT-LINKS-CONTRACT.md): its text came from a remote party
// holding the token, and a leaked token writing ![x](~/repo/.env) must not
// make the desktop upload that file. origin_token_id never changes after
// creation, so revoking the token does not make its text the owner's.
//
// A request counts too: it becomes a real share the moment its recipient
// accepts, with no step by the owner, so the document is already out.
export const AUDIENCE_SQL = `( EXISTS (SELECT 1 FROM shares s WHERE s.doc_id = d.id)
            OR ${docRequestedSql("d.id")}
            OR EXISTS (SELECT 1 FROM pending_shares p WHERE p.doc_id = d.id)
            OR EXISTS (SELECT 1 FROM public_links l WHERE l.doc_id = d.id) )`;

export function sharedOutDocIds(userId: string): Set<string> {
  const rows = db
    .prepare(
      `SELECT d.id FROM docs d
       WHERE d.owner_id = ? AND d.deleted_at IS NULL
         AND ( d.origin_token_id IS NOT NULL OR ${AUDIENCE_SQL} )`
    )
    .all(userId) as Array<{ id: string }>;
  return new Set(rows.map((r) => r.id));
}

// The same question about one document, asked without naming an owner: the
// link route needs it for the document in hand, whoever is calling.
export function isSharedOut(docId: string): boolean {
  return !!db
    .prepare(
      `SELECT 1 FROM docs d
       WHERE d.id = ? AND d.deleted_at IS NULL
         AND ( d.origin_token_id IS NOT NULL OR ${AUDIENCE_SQL} )`
    )
    .get(docId);
}

// Whether anybody but the owner can read a document: a member, a pending
// invite or a public link. Agent tokens may not change such a document
// (agent-docs.ts): what other people already read stays what they read.
export function hasAudience(docId: string): boolean {
  return !!db.prepare(`SELECT 1 FROM docs d WHERE d.id = ? AND ${AUDIENCE_SQL}`).get(docId);
}

// Owned, non-deleted docs that have at least one member or pending invite —
// the "shared by me" tab. Counts members and pending invites separately.
export function docsSharedByMe(userId: string) {
  return db
    .prepare(
      `SELECT d.id, d.name, d.updated_at,
              (SELECT COUNT(*) FROM shares s WHERE s.doc_id = d.id)
                + (SELECT COUNT(*) FROM share_requests r WHERE r.kind = 'doc' AND r.doc_id = d.id) AS member_count,
              (SELECT COUNT(*) FROM pending_shares p WHERE p.doc_id = d.id) AS pending_count
       FROM docs d
       WHERE d.owner_id = ? AND d.deleted_at IS NULL
         AND ( EXISTS (SELECT 1 FROM shares s WHERE s.doc_id = d.id)
            OR ${docRequestedSql("d.id")}
            OR EXISTS (SELECT 1 FROM pending_shares p WHERE p.doc_id = d.id) )
       ORDER BY d.updated_at DESC`
    )
    .all(userId) as Array<{
    id: string;
    name: string;
    updated_at: string;
    member_count: number;
    pending_count: number;
  }>;
}

// People the caller has shared with or been shared with, for the share
// dialog's "Add people" suggestions. Three sources: members of the caller's
// documents, invites the caller sent that are still waiting, and owners of
// documents shared with the caller. One row per address, newest first, never
// the caller. Every address here is one the caller typed into a share, or one
// whose owner shared a document with them, so nothing new is disclosed.
export const SHARE_CONTACTS_LIMIT = 50;
export function shareContactsFor(userId: string, ownEmail?: string | null) {
  const rows = db
    .prepare(
      `SELECT email, MAX(name) AS name, MAX(at) AS at FROM (
         SELECT lower(u.email) AS email, NULLIF(u.name, '') AS name, s.created_at AS at
           FROM shares s
           JOIN docs d ON d.id = s.doc_id
           JOIN user u ON u.id = s.user_id
          WHERE d.owner_id = ? AND d.deleted_at IS NULL AND s.user_id <> ?
         UNION ALL
         SELECT lower(u.email) AS email, NULLIF(u.name, '') AS name, r.created_at AS at
           FROM share_requests r
           JOIN docs d ON d.id = r.doc_id AND r.kind = 'doc'
           JOIN user u ON u.id = r.recipient_id
          WHERE d.owner_id = ? AND d.deleted_at IS NULL AND r.recipient_id <> ?
         UNION ALL
         SELECT lower(p.email) AS email, NULL AS name, p.created_at AS at
           FROM pending_shares p
           JOIN docs d ON d.id = p.doc_id
          WHERE d.owner_id = ? AND d.deleted_at IS NULL
         UNION ALL
         SELECT lower(o.email) AS email, NULLIF(o.name, '') AS name, s.created_at AS at
           FROM shares s
           JOIN docs d ON d.id = s.doc_id
           JOIN user o ON o.id = d.owner_id
          WHERE s.user_id = ? AND d.deleted_at IS NULL AND d.owner_id <> ? AND ${ACCEPTED}
       )
       WHERE email IS NOT NULL AND email <> ''
       GROUP BY email
       ORDER BY at DESC
       LIMIT ?`
    )
    .all(userId, userId, userId, userId, userId, userId, userId, SHARE_CONTACTS_LIMIT + 1) as Array<{
    email: string;
    name: string | null;
    at: string;
  }>;
  const self = (ownEmail ?? "").trim().toLowerCase();
  return rows
    .filter((r) => r.email !== self)
    .slice(0, SHARE_CONTACTS_LIMIT)
    .map((r) => ({ email: r.email, name: r.name }));
}

export const shares = new Hono();

// Current user's explicit access level for this doc. The renderer must not infer
// ownership from the member list because owners are intentionally absent from
// `shares`.
shares.get("/:id/access", async (c) => {
  const user = await requireUser(c);
  if (!user) return c.json({ error: "unauthorized" }, 401);
  const access = shareAccessSummary(c.req.param("id"), user.id);
  if (!access.canRead) return c.json({ error: "forbidden" }, 403);
  return c.json({ access });
});

// List members + pending invites (owner or member can see)
shares.get("/:id/shares", async (c) => {
  const user = await requireUser(c);
  if (!user) return c.json({ error: "unauthorized" }, 401);
  const docId = c.req.param("id");
  const level = accessLevel(docId, user.id);
  if (!canReadLevel(level)) return c.json({ error: "forbidden" }, 403);
  // Somebody whose share is still a request (they have not accepted the
  // owner yet, or never will) is the owner's to see, as waiting, read from
  // share_requests. Blocked and unanswered look the same here on purpose:
  // the owner must not be able to tell that somebody blocked them. Other
  // members see only real members.
  const rows = db
    .prepare(
      `SELECT s.user_id, s.role, s.created_at, u.email, u.name
       FROM shares s JOIN user u ON u.id = s.user_id JOIN docs d ON d.id = s.doc_id
       WHERE s.doc_id = ? AND ${ACCEPTED}`
    )
    .all(docId) as Array<Record<string, unknown>>;
  const owner = canManageLevel(level);
  const members = owner
    ? [...rows.map((r) => ({ ...r, waiting: false })), ...waitingOn(db, "doc", docId).map((r) => ({ ...r, waiting: true }))]
    : rows;
  // Pending invite emails are owner management state, not collaborator presence.
  const pending = canManageLevel(level)
    ? listPendingForDoc(docId).map((p) => ({
        user_id: null,
        role: p.role,
        created_at: p.created_at,
        email: p.email,
        name: null,
        pending: true,
      }))
    : [];
  return c.json({ shares: [...members, ...pending] });
});

// Share with an email — existing user becomes a member now; an unknown email
// becomes a pending invite (emailed) that auto-claims when they join. Never
// errors on "no account yet".
shares.post("/:id/shares", async (c) => {
  const user = await requireUser(c);
  if (!user) return c.json({ error: "unauthorized" }, 401);
  const docId = c.req.param("id");
  if (!canManageLevel(accessLevel(docId, user.id))) return c.json({ error: "forbidden" }, 403);
  const { email, role } = (await c.req.json()) as {
    email: string;
    role: "viewer" | "editor";
  };
  const cleanEmail = typeof email === "string" ? email.toLowerCase().trim() : "";
  if (!cleanEmail || !["viewer", "editor"].includes(role)) {
    return c.json({ error: "bad request" }, 400);
  }
  if (cleanEmail === (user.email ?? "").toLowerCase()) {
    return c.json({ error: "That's you" }, 400);
  }
  // Before anything changes: a refused invite must not leave a pending row or
  // a membership behind any more than it may send mail.
  const allowed = inviteLimiter.take(user.id, cleanEmail);
  if (!allowed.ok) {
    c.header("Retry-After", String(allowed.retryAfterSeconds));
    return c.json({ error: "Too many invitations right now. Try again later." }, 429);
  }
  const doc = db
    .prepare("SELECT name FROM docs WHERE id = ?")
    .get(docId) as { name: string };
  // Both are typed by the caller and land in mail sent from Markie's domain,
  // so they lose links and markup first (invite-guard.ts). The email address
  // fallback is the inviter's own verified address, which is the one thing in
  // the message that honestly says who sent it.
  const inviter = plainEmailText(user.name ?? "", 60) || user.email;
  const docName = plainEmailText(doc.name, 120) || "a document";

  let recipient: ReturnType<typeof pendingStore.shareWithEmail>;
  try {
    recipient = pendingStore.shareWithEmail(docId, cleanEmail, role, user.id);
  } catch (err) {
    // The same refusal whether or not they blocked the owner: the cap counts
    // hidden requests too.
    if (err instanceof RequestLimitError) return c.json({ error: err.message }, 429);
    throw err;
  }
  if (recipient?.id === user.id) return c.json({ error: "That's you" }, 400);

  if (recipient && senderState(db, recipient.id, user.id) !== "accepted") {
    // An account that has not accepted this owner gets a request, not a
    // document: the share row exists, and nothing reads it until they accept
    // (share-people-store.ts). The mail names the sender and the file, never
    // the content, and carries no link to the document. Somebody who blocked
    // the owner gets no mail at all, and the owner gets the same answer
    // either way, so blocking cannot be told apart from silence.
    // The mail is not awaited, so the answer takes as long whether or not
    // one was sent: waiting on the provider only for unblocked recipients
    // would let the owner time a block.
    if (senderState(db, recipient.id, user.id) !== "blocked") {
      const from = user.email ? `${inviter} (${user.email})` : inviter;
      void sendEmail({
        to: recipient.email,
        subject: `${inviter} wants to share “${docName}” with you`,
        text: `${from} wants to share "${docName}" with you on Markie.\n\n${REQUEST_LINE}\n\nGet Markie: ${primaryDownloadCta(DOWNLOAD_SITE).href}`,
        html: requestHtml(inviter, user.email ?? "", docName),
      }).catch((err) => console.error("request mail failed:", err instanceof Error ? err.message : err));
    }
    return c.json({ ok: true, status: "requested", userId: recipient.id, role });
  }

  if (recipient) {
    // An account that accepted this owner → real member immediately.
    // Their own link to their own copy. Scoped to this person and this
    // document, and re-checked against their share row on every open, so
    // removing them from the document kills it.
    const link = docLink(docId, ensureShareToken(docId, recipient.id));
    // The link opens only once its reader is signed in as this account, so
    // the mail names the account rather than promising the link on its own.
    await sendEmail({
      to: recipient.email,
      subject: `${inviter} shared “${docName}” with you`,
      text: `${inviter} shared "${docName}" with you on Markie as ${
        role === "editor" ? "an editor" : "a viewer"
      }.\n\nRead it here: ${link}\n\nOr open it straight in Markie: ${appLink(docId)}\n\n${memberSignInLine(recipient.email)}`,
      html: addedHtml(inviter, docName, role, link, appLink(docId), recipient.email),
    });
    return c.json({ ok: true, status: "member", userId: recipient.id, role });
  }

  // Unknown email → pending invite + a friendly nudge to join. The invite's
  // own token is the link; this used to mint a public link, which made the
  // document readable by anyone holding the URL and kept working after the
  // invite was withdrawn.
  const inviteToken = addPending(docId, cleanEmail, role, user.id);
  const previewUrl = docLink(docId, inviteToken);
  // The invite opens only for an account holding the invited address, so the
  // mail says so instead of promising a read without one.
  // When they make the account, the invite becomes a request like any other
  // (pending.ts claim, then share-people-store.ts): it lands once they accept.
  const from = user.email ? `${inviter} (${user.email})` : inviter;
  await sendEmail({
    to: cleanEmail,
    subject: `${inviter} wants to share “${docName}” with you`,
    text: `${from} wants to share "${docName}" with you on Markie.\n\nStart here: ${previewUrl}\n\n${inviteSignInLine(cleanEmail)} ${REQUEST_LINE}\n\nThis link was sent to you alone. Don't forward it.`,
    html: inviteHtml(inviter, user.email ?? "", docName, previewUrl, cleanEmail),
  });
  return c.json({ ok: true, status: "invited", email: cleanEmail, role });
});

// Remove a member (by user id) or a pending invite (by email) — owner only.
shares.delete("/:id/shares/:idOrEmail", async (c) => {
  const user = await requireUser(c);
  if (!user) return c.json({ error: "unauthorized" }, 401);
  const docId = c.req.param("id");
  if (!canManageLevel(accessLevel(docId, user.id))) return c.json({ error: "forbidden" }, 403);
  const target = decodeURIComponent(c.req.param("idOrEmail"));
  const result = db.transaction(() => {
    const memberId = target.includes("@") ? pendingStore.verifiedUserForEmail(target) : target;
    const removedMember = memberId ? pendingStore.revokeMember(docId, memberId) : false;
    const removedPending = target.includes("@") ? removePending(docId, target) : false;
    // Whoever was removed may have kept the public URL, and it needs no
    // account. A fresh token in the same transaction means there is no moment
    // where they are off the document but the old URL still opens it.
    const rotatedToken =
      removedMember || removedPending ? rotatePublicLink(docId, db) : null;
    return { memberId, removedMember, removedPending, rotatedToken };
  }).immediate();
  // Removing the row is not enough on its own: a live collaboration socket
  // outlives it, so hang up on the socket too.
  if (result.removedMember && result.memberId) disconnectUser(docId, result.memberId);
  // The same for an open Live Doc tab.
  recheckLiveDocChannels(docId);
  if (!result.removedMember && !result.removedPending) {
    return c.json({ error: "not found" }, 404);
  }
  if (result.rotatedToken) {
    return c.json({ ok: true, publicLinkRotated: true, url: publicUrl(result.rotatedToken) });
  }
  return c.json({ ok: true, publicLinkRotated: false });
});

// Current public link for a doc. Owner only: the URL needs no account, so a
// member who saw it could keep reading after being removed. Everyone else gets
// a 403 that says nothing about whether a link exists. null when none does.
shares.get("/:id/public-link", async (c) => {
  const user = await requireUser(c);
  if (!user) return c.json({ error: "unauthorized" }, 401);
  const docId = c.req.param("id");
  if (!canManageLevel(accessLevel(docId, user.id))) return c.json({ error: "forbidden" }, 403);
  const token = getPublicLinkToken(docId);
  return c.json({ url: token ? publicUrl(token) : null });
});

// Create (or return) the public link — owner only.
shares.post("/:id/public-link", async (c) => {
  const user = await requireUser(c);
  if (!user) return c.json({ error: "unauthorized" }, 401);
  const docId = c.req.param("id");
  if (!canManageLevel(accessLevel(docId, user.id))) return c.json({ error: "forbidden" }, 403);
  const token = createOrGetPublicLink(docId, user.id);
  // A Live Doc is never public (public-links.ts).
  if (!token) return c.json(LIVE_DOC_PRIVATE, 409);
  return c.json({ url: publicUrl(token) });
});

// Revoke the public link — owner only.
shares.delete("/:id/public-link", async (c) => {
  const user = await requireUser(c);
  if (!user) return c.json({ error: "unauthorized" }, 401);
  const docId = c.req.param("id");
  if (!canManageLevel(accessLevel(docId, user.id))) return c.json({ error: "forbidden" }, 403);
  revokePublicLink(docId);
  return c.json({ ok: true });
});

function publicUrl(token: string): string {
  return `${DOCS_BASE}/s/${token}`;
}

// A recipient's personal link to one document on the web.
function docLink(docId: string, token: string): string {
  return `${DOCS_BASE}/d/${encodeURIComponent(docId)}?k=${encodeURIComponent(token)}`;
}

// Opens the document in the desktop app, in the reader's own Library, synced
// and live. No token: the app is already signed in, so it fetches the document
// with the reader's own credentials rather than the email's.
function appLink(docId: string): string {
  return `markie://doc?id=${encodeURIComponent(docId)}&src=${encodeURIComponent(MARKIE_SITE)}`;
}

// What the reader has to do before a share link opens. One wording for the
// text and html bodies, so the two never promise different things.
function memberSignInLine(email: string): string {
  if (accountIdentitiesEnabled) return `Only the Markie account for ${email} can open this link. You can sign in with any verified email linked to that account.`;
  return `Sign in to Markie as ${email} to open it. The link does not work for anyone else.`;
}

function inviteSignInLine(email: string): string {
  if (accountIdentitiesEnabled) return `Sign in to a Markie account with ${email} as a verified email. If you already use Markie, you can link that address in Settings instead of creating a second account.`;
  return `First create your Markie account with this email address, ${email}. If you already have an account with it, sign in.`;
}

// What a request asks the recipient to do. Nothing arrives until they accept.
const REQUEST_LINE =
  "Nothing reaches your Markie until you accept them. Open Markie and look in Requests to accept or decline.";

function requestHtml(inviter: string, inviterEmail: string, docName: string): string {
  const download = primaryDownloadCta(DOWNLOAD_SITE);
  return `<div style="font-family:system-ui,-apple-system,sans-serif;max-width:460px;margin:0 auto;color:#2C2C2C">
  ${EMAIL_LOGO}
  <h2 style="font-size:19px;margin:8px 0 4px">${escapeHtml(inviter)} wants to share a document with you</h2>
  <p style="font-size:14px;line-height:1.5;color:#3f3f46">${escapeHtml(inviter)}${inviterEmail ? ` (${escapeHtml(inviterEmail)})` : ""} wants to share <strong>${escapeHtml(docName)}</strong> with you on Markie.</p>
  <p style="font-size:14px;line-height:1.5;color:#3f3f46">${escapeHtml(REQUEST_LINE)}</p>
  <p style="font-size:13px;line-height:1.7;color:#3f3f46">Don't have Markie yet? <a href="${escapeHtml(download.href)}" style="color:#2C2C2C;font-weight:600;text-decoration-color:#EC4431">${escapeHtml(download.label)}</a></p>
</div>`;
}

// ── playful invite email bodies ──
function inviteHtml(
  inviter: string,
  inviterEmail: string,
  docName: string,
  previewUrl: string,
  email: string
): string {
  const download = primaryDownloadCta(DOWNLOAD_SITE);
  return `<div style="font-family:system-ui,-apple-system,sans-serif;max-width:460px;margin:0 auto;color:#2C2C2C">
  ${EMAIL_LOGO}
  <h2 style="font-size:19px;margin:8px 0 4px">${escapeHtml(inviter)} wants to share a document with you</h2>
  <p style="font-size:14px;line-height:1.5;color:#3f3f46">${escapeHtml(inviter)}${inviterEmail ? ` (${escapeHtml(inviterEmail)})` : ""} wants to share <strong>${escapeHtml(docName)}</strong> with you on Markie.</p>
  <p style="font-size:14px;line-height:1.5;color:#3f3f46">${escapeHtml(inviteSignInLine(email))} ${escapeHtml(REQUEST_LINE)}</p>
  <p style="margin:20px 0">
    <a href="${escapeHtml(previewUrl)}" style="background:#2C2C2C;color:#ffffff;text-decoration:none;font-weight:600;font-size:14px;padding:10px 18px;border-radius:8px;display:inline-block">Get started →</a>
  </p>
  <p style="font-size:13px;line-height:1.7;color:#3f3f46">Or get the app: <a href="${escapeHtml(download.href)}" style="color:#2C2C2C;font-weight:600;text-decoration-color:#EC4431">${escapeHtml(download.label)}</a></p>
  <p style="font-size:12px;line-height:1.6;color:#71717a">This link was sent to you alone and opens nothing else. Please don't forward it.</p>
</div>`;
}

function addedHtml(
  inviter: string,
  docName: string,
  role: "viewer" | "editor",
  webUrl: string,
  appUrl: string,
  email: string
): string {
  return `<div style="font-family:system-ui,-apple-system,sans-serif;max-width:460px;margin:0 auto;color:#2C2C2C">
  ${EMAIL_LOGO}
  <h2 style="font-size:19px;margin:8px 0 4px">${escapeHtml(inviter)} shared ${escapeHtml(docName)} with you</h2>
  <p style="font-size:14px;line-height:1.5;color:#3f3f46">You have ${role === "editor" ? "<strong>edit</strong> access, so you can work on it together, live." : "<strong>view</strong> access."}</p>
  <p style="margin:20px 0">
    <a href="${escapeHtml(webUrl)}" style="background:#2C2C2C;color:#ffffff;text-decoration:none;font-weight:600;font-size:14px;padding:10px 18px;border-radius:8px;display:inline-block">Read it →</a>
    <a href="${escapeHtml(appUrl)}" style="color:#2C2C2C;font-weight:600;font-size:14px;padding:10px 14px;display:inline-block;text-decoration-color:#EC4431">Open in Markie</a>
  </p>
  <p style="font-size:12px;line-height:1.6;color:#71717a">${escapeHtml(memberSignInLine(email))}</p>
</div>`;
}

// Every membership for a doc, dropped in one go when the owner deletes it, so
// nobody keeps a seat at a row that no longer has content.
// Requests on it go too.
export function removeDocShares(docId: string): number {
  removeDocRequests(db, "doc", docId);
  return db.prepare("DELETE FROM shares WHERE doc_id = ?").run(docId).changes;
}
