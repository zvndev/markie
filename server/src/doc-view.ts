// Reading a shared document on the web, scoped to the person it was shared
// with. Markie documents are never public: there is no URL here that shows a
// document to someone who is not signed in as a member of it.
//
// One way in: a signed-in session (the web sign-in's cookie, or a Bearer
// token), whose account is checked live against the share tables on every
// request. Removing someone takes effect on their next request.
//
// The ?k=<token> on an emailed link authorizes nothing. Email gets forwarded,
// so a token that opened the document would hand it to whoever the email
// reached. It only decides what a reader who is not signed in sees next:
//
//   a member's token   a redirect to the web sign-in, which comes back here
//   an open invite's   a page naming the invited address, since signing in or
//                      making an account with that address is how it opens
//
// A verified account arriving with an open invite for this document claims it
// here, through the same verified-address gate the Library listing uses.
//
// Anything else gets an access page that names no document, so the route
// cannot be used to discover which document ids exist.
//
// With the web app built (web-app.ts), a reader and a browser with no
// session here both get the read view instead: the app's shell, the same
// bundle for every id, which reads the document from the API with the
// browser's own session and shows a signed-out browser the sign-in. The
// invite page and the wrong-account page stay server pages, and ?view=1
// keeps the static page for a signed-in reader.
import { Hono, type Context } from "hono";
import { openDatabase } from "./db.ts";
import { auth } from "./auth.ts";
import {
  accessLevel,
  accessOnOpen,
  canEditLevel,
  canReadLevel,
  memberForToken,
} from "./shares.ts";
import { pendingForToken } from "./pending.ts";
import { accountIdentitiesEnabled } from "./account-context.ts";
import { sharedPageLinkFor } from "./doc-links.ts";
import { assetRefsFor, assetVersion, serveAsset } from "./assets.ts";
import { deployment } from "./deployment.ts";
import { renderAccessRequiredPage, renderSharedDocPage } from "./render.ts";
import { renderSignInNotice, webSignInHref } from "./web-signin.ts";
import { downloadFilename } from "./doc-meta.ts";
import { privateShell, webAppAvailable, webAppShell } from "./web-app.ts";
import { docsHostConfig, isNavigation, onApiHost } from "./docs-host.ts";
import { hostOf } from "./canonical-host.ts";
import { platformAccessLevel } from "./document-platform-store.ts";
import { requestFor } from "./share-people-store.ts";

const db = openDatabase();

const MARKIE_SITE = deployment().siteUrl;
// Web sign-in runs on this server's own origin (BETTER_AUTH_URL), where its
// session cookie lives, wherever the page that links to it was served. A
// page served through the docs host's proxy never sees that cookie, which is
// why a reader there gets the read view (below): it asks this origin for the
// session directly.
const AUTH_BASE = deployment().origin;

export const docView = new Hono();

interface DocRow {
  id: string;
  name: string;
  content: string;
  owner_id: string;
  format: string;
}

function loadDoc(docId: string): DocRow | null {
  return (
    (db
      .prepare(
        "SELECT id, name, content, owner_id, format FROM docs WHERE id = ? AND deleted_at IS NULL"
      )
      .get(docId) as DocRow | undefined) ?? null
  );
}

// The account chip in the bar: the address, which is what someone recognises
// as "me", or the name when there is none.
function accountLabel(userId: string): string | null {
  const row = db
    .prepare("SELECT name, email FROM user WHERE id = ?")
    .get(userId) as { name: string | null; email: string | null } | undefined;
  return row?.email || row?.name || null;
}

function inviterName(userId: string): string | null {
  const row = db
    .prepare("SELECT name, email FROM user WHERE id = ?")
    .get(userId) as { name: string | null; email: string | null } | undefined;
  return row?.name || row?.email || null;
}

// A Word, RTF or ODT file lives in the document platform's store, not in
// docs, with its own members (dp_members) and no invites or member tokens.
// /d/<id> is its read view too, so a signed-in account reads it under that
// store's ACL: its owner or a member, nobody else, and never through a public
// link (that is /s/<token>). A text document's id is checked first; the
// platform's ids are server-minted UUIDs.
function platformDocName(docId: string): string | null {
  try {
    const row = db.prepare("SELECT name FROM dp_documents WHERE id = ?").get(docId) as { name: string } | undefined;
    return row?.name ?? null;
  } catch {
    // A database that never held the platform tables holds no such document.
    return null;
  }
}

/** What this request may do with this document, and what to show if nothing. */
export type DocAccess =
  /** A signed-in account that passes accessLevel. The only kind that reads. */
  | { kind: "reader"; canEdit: boolean; userId: string }
  /**
   * Signed in, but not as anyone this document is shared with. invitedEmail is
   * set when the request also carries this document's open invite, so the
   * page can say which address to use; the holder already saw that address in
   * the email.
   */
  | { kind: "wrong-account"; signedInAs: string; invitedEmail: string | null }
  /**
   * Signed in as the person this document was shared with, but they have not
   * accepted its owner yet, so it is a request and reads nothing. The page
   * names the sender and the file, which the request already shows them.
   */
  | { kind: "request"; senderName: string | null; senderEmail: string; docName: string }
  /** Nobody signed in, holding a current member's link to this document. */
  | { kind: "member-link" }
  /** Nobody signed in, holding this document's open invite. */
  | { kind: "invite"; email: string }
  | { kind: "none" };

// Decide what this request gets. Reading is decided by the session alone; the
// token only chooses which refusal to show someone who is not signed in.
export async function resolveViewer(
  docId: string,
  token: string | null,
  headers: Headers
): Promise<DocAccess> {
  const pending = token ? pendingForToken(token) : null;
  // The token must belong to the document being asked for, or one invite
  // would put its address on the page for every other document id.
  const invite = pending && pending.docId === docId ? pending : null;

  const session = await auth.api.getSession({ headers });
  const user = session?.user;
  if (user?.id) {
    const level = accessOnOpen(docId, user);
    if (canReadLevel(level)) return { kind: "reader", canEdit: canEditLevel(level), userId: user.id };
    const platform = platformAccessLevel(db, docId, user.id);
    if (platform) return { kind: "reader", canEdit: platform !== "viewer", userId: user.id };
    const request = requestFor(db, user.id, docId);
    if (request) {
      return { kind: "request", senderName: request.sender.name, senderEmail: request.sender.email, docName: request.name };
    }
    return { kind: "wrong-account", signedInAs: user.email ?? "", invitedEmail: invite?.email ?? null };
  }

  if (token) {
    const member = memberForToken(token);
    // A token that outlived its member's access is just a stranger's request.
    if (member && member.docId === docId && canReadLevel(accessLevel(docId, member.userId))) {
      return { kind: "member-link" };
    }
    if (invite) return { kind: "invite", email: invite.email };
  }
  return { kind: "none" };
}

// Every /d/ response, refusals and redirects included. The URL a reader
// arrives on can carry their personal token, so it stays out of shared caches
// and out of the referrer of anything the page links to. Set here rather than
// inherited from the website, which does not own these responses: they are
// served through a rewrite and must carry their own policy.
function keepPrivate(c: Context) {
  c.header("Cache-Control", "private, no-store");
  c.header("Referrer-Policy", "no-referrer");
  c.header("X-Content-Type-Options", "nosniff");
  c.header("X-Frame-Options", "DENY");
}

function invitePage(docId: string, doc: DocRow, email: string): string {
  const sharedBy = inviterName(doc.owner_id);
  const href = webSignInHref(AUTH_BASE, docId);
  // The name and the sharer are already in the invite email's subject and
  // body, so naming them here tells the token's holder nothing new. The
  // content stays behind the sign-in.
  return renderSignInNotice({
    title: "Sign in to read this",
    heading: "Sign in to open this document",
    lines: [
      [sharedBy ? `${sharedBy} wants to share "${doc.name}" with ` : `Someone wants to share "${doc.name}" with `, { strong: email }, "."],
      [accountIdentitiesEnabled
        ? "Sign in to the Markie account that has verified this email. If you already use Markie, you can link the address in Settings instead of creating another account."
        : "Sign in with that address, or make your Markie account with it. We'll email you a code to prove it's yours."],
      ["Then accept them in Markie's Requests to open it. Nothing they share reaches you until you do."],
    ],
    action: href ? { href, label: "Sign in or create your account" } : null,
  });
}

// Names the account the browser is signed in as, which the browser already
// knows, and nothing about the document: the same page answers for a document
// that does not exist.
function wrongAccountPage(docId: string, signedInAs: string, invitedEmail: string | null): string {
  const href = webSignInHref(AUTH_BASE, docId, { switchAccount: true });
  return renderSignInNotice({
    title: "No access",
    heading: "This account can't open this document",
    lines: [
      signedInAs ? ["You're signed in as ", { strong: signedInAs }, "."] : ["You're signed in to Markie."],
      invitedEmail
        ? ["It was shared with ", { strong: invitedEmail }, ". Sign in to the account that has verified this address."]
        : ["If another Markie account has access, sign in to that account."],
    ],
    action: href ? { href, label: "Sign in with a different account" } : null,
  });
}

// The recipient of a share they have not accepted yet. Says who and what, and
// where to accept; the content stays out until they do.
function requestPage(access: Extract<DocAccess, { kind: "request" }>): string {
  const who = access.senderName ? `${access.senderName} (${access.senderEmail})` : access.senderEmail;
  return renderSignInNotice({
    title: "Waiting for you to accept",
    heading: "Accept this person to open it",
    lines: [
      [`${who} wants to share "${access.docName}" with you.`],
      ["Nothing they share reaches your Markie until you accept them. Open Markie and look in Requests to accept or decline."],
    ],
    action: null,
  });
}

docView.get("/d/:id", async (c) => {
  keepPrivate(c);
  const docId = c.req.param("id");
  const token = c.req.query("k") ?? null;
  const access = await resolveViewer(docId, token, c.req.raw.headers);
  // The sign-in link names only the id the browser already asked for, and is
  // offered whether or not the document exists, so it reveals nothing.
  const signIn = webSignInHref(AUTH_BASE, docId);
  // 403 for both "no access" and "no such document": telling them apart would
  // turn this route into a way to enumerate document ids.
  const accessRequired = () => c.html(renderAccessRequiredPage(MARKIE_SITE, signIn), 403);
  const webApp = webAppAvailable();
  const scriptless = c.req.query("view") === "1";
  const hosts = docsHostConfig();
  const docsHost = hosts.docsOrigin ? new URL(hosts.docsOrigin) : null;
  const separateHost = docsHost && !hosts.apiOrigins.some(o => new URL(o).host === docsHost.host);
  // The read view: the web app's shell, which renders the document in the
  // browser with what the API origin gives this browser's own session
  // (src/web/doc-view.tsx). The shell is the same public bundle for every
  // id and every reader and names nothing about either, so serving it says
  // nothing about the document. A browser that opened this on one of the
  // API names, as it does coming back from the sign-in, is sent to the same
  // view on the docs host when there is one. That URL names only the id,
  // never the ?k= token: the view reads with the session.
  const readView = () => {
    if (separateHost && onApiHost(c.req.raw, hosts)) {
      return c.redirect(`${docsHost.origin}/d/${encodeURIComponent(docId)}`, 302);
    }
    return privateShell(webAppShell({ apiOrigin: AUTH_BASE }));
  };

  // An open invite keeps its page, which names the address to sign in with.
  // Signing in on this origin brings the browser back to /d/<id> with a
  // session, and the claim in resolveViewer makes it a reader.
  if (access.kind === "invite") {
    // The docs proxy cannot see the API's host-only cookie. Let the API
    // check it before showing a sign-in notice. Keep only the validated
    // invitation on this hop; a reader returns via readView without it.
    // The marker prevents a second hop even if a proxy keeps reporting
    // the docs host on a direct request. It never influences access.
    const host = hostOf(c.req.header("x-forwarded-host")) ?? hostOf(c.req.header("host")) ?? new URL(c.req.url).host;
    if (token && signIn && webApp && !scriptless && isNavigation(c.req.raw) && separateHost &&
        (host === docsHost.host || c.req.header("x-vercel-id") !== undefined) && c.req.query("checked") !== "1") {
      return c.redirect(`${AUTH_BASE}/d/${encodeURIComponent(docId)}?k=${encodeURIComponent(token)}&checked=1`, 302);
    }
    const doc = loadDoc(docId);
    return doc ? c.html(invitePage(docId, doc, access.email), 401) : accessRequired();
  }
  if (access.kind === "wrong-account") {
    return c.html(wrongAccountPage(docId, access.signedInAs, access.invitedEmail), 403);
  }
  if (access.kind === "request") {
    // After sign-in, the browser lands on the API host first. Let the
    // reader offer acceptance there too; the shell contains no document.
    if (webApp && !scriptless && signIn && isNavigation(c.req.raw)) return readView();
    return c.html(requestPage(access), 403);
  }
  // Nobody signed in that this request carries. Through the docs host's proxy
  // that is every request, since the session cookie is on this server's own
  // origin. With the web app here, the read view decides: it asks this origin
  // for the session, shows a signed-out browser the sign-in, and reads only
  // what the account may read, so the same shell answers for every id and
  // tells nobody anything. Without it, the old refusals.
  // ?view=1 asks for the server's own pages throughout, with no script: the
  // static document for a reader, the old refusals for anyone else.
  if (access.kind === "member-link" || access.kind === "none") {
    if (webApp && !scriptless) return readView();
    if (access.kind === "member-link") return signIn ? c.redirect(signIn, 302) : accessRequired();
    return accessRequired();
  }
  const doc = loadDoc(docId);
  if (!doc) {
    // A reader of a Word, RTF or ODT file: the read view draws it with the
    // desktop's own Word engine. There is no scriptless page for one, so
    // ?view=1, or a server without the build, says where it opens instead.
    const officeName = platformDocName(docId);
    if (!officeName) return accessRequired();
    if (webApp && !scriptless) return readView();
    return c.html(renderSignInNotice({
      title: officeName,
      heading: officeName,
      lines: [["Word, RTF and OpenDocument files open in Markie, on the web or in the desktop app, not as a page here."]],
      action: webApp ? { href: `/app/d/${encodeURIComponent(docId)}`, label: "Open in Markie" } : null,
    }));
  }

  // A signed-in reader gets the read view too, never the editor: Edit is a
  // button in its bar for an account that may edit. ?view=1 asks for this
  // static page instead, so the scriptless view stays one link away for a
  // browser signed in on this origin.
  if (webApp && !scriptless) return readView();

  const refs = assetRefsFor(docId);
  // ?v= carries the hash this ref currently points at. The asset route
  // ignores it, but the URL is what a browser caches against, and the
  // response is fresh for an hour: without it, relinking a.png to new bytes
  // leaves the same URL and a browser may legally keep showing the old
  // picture, with no request for an ETag to answer. No ?k=: the asset is
  // read with the same session as this page, and copying the token into
  // every src would only spread it.
  const assetUrlFor = (ref: string) => {
    const row = refs.get(ref);
    if (!row) return null;
    return `/d/${encodeURIComponent(docId)}/assets?ref=${encodeURIComponent(ref)}&v=${assetVersion(row.hash)}`;
  };
  return c.html(
    renderSharedDocPage({
      title: doc.name,
      markdown: doc.content,
      docId,
      siteUrl: MARKIE_SITE,
      sharedBy: inviterName(doc.owner_id),
      canEdit: access.canEdit,
      assetUrlFor,
      docLinkFor: sharedPageLinkFor(docId, access.userId),
      // A Darkmown document never runs on the web: render.ts shows its source.
      format: doc.format,
      nav: { webApp, account: accountLabel(access.userId) },
    })
  );
});

// The raw text and the assets answer a link without a session with a bare 401:
// there is no page to show, and the HTML route is where a reader signs in.
const SIGN_IN_FIRST = "Sign in to read this document.";

docView.get("/d/:id/raw", async (c) => {
  keepPrivate(c);
  const docId = c.req.param("id");
  const access = await resolveViewer(docId, c.req.query("k") ?? null, c.req.raw.headers);
  if (access.kind === "member-link" || access.kind === "invite") return c.text(SIGN_IN_FIRST, 401);
  if (access.kind !== "reader") return c.text("Not found", 403);
  const doc = loadDoc(docId);
  if (!doc) return c.text("Not found", 403);

  const filename = downloadFilename(doc.name, doc.format);
  const asciiFallback = filename.replace(/[^\x20-\x7E]/g, "_");
  c.header("Content-Type", "text/markdown; charset=utf-8");
  c.header(
    "Content-Disposition",
    `attachment; filename="${asciiFallback}"; filename*=UTF-8''${encodeURIComponent(filename)}`
  );
  return c.body(doc.content);
});

docView.get("/d/:id/assets", async (c) => {
  keepPrivate(c);
  const docId = c.req.param("id");
  const access = await resolveViewer(docId, c.req.query("k") ?? null, c.req.raw.headers);
  if (access.kind === "member-link" || access.kind === "invite") return c.text(SIGN_IN_FIRST, 401);
  if (access.kind === "wrong-account" || access.kind === "request") return c.text("Not found", 403);
  if (access.kind !== "reader") return c.text("Not found", 404);
  if (!loadDoc(docId)) return c.text("Not found", 404);
  // A served asset carries its own private, hour-long caching (assets.ts),
  // which the ?v= in its URL relies on; this response replaces the headers
  // set above.
  return serveAsset(c, docId, c.req.query("ref") ?? "");
});
