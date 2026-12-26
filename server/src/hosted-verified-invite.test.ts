// A browser on the docs host has no API cookie to send to the proxy. Check
// the actual browser hand-off, plus a direct read made by the web bundle.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash, randomUUID } from "node:crypto";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { getMigrations } from "better-auth/db/migration";
import { acceptSender, signUpVerified } from "./test-users.ts";

const dir = mkdtempSync(join(tmpdir(), "markie-hosted-invite-"));
const API = "http://localhost:8787", DOCS = "https://docs.markie.test";
process.env.DB_PATH = join(dir, "test.db");
process.env.MARKIE_WEB_DIST = dir;
process.env.MARKIE_DOCS_ORIGIN = DOCS;
process.env.BETTER_AUTH_URL = API;
process.env.BETTER_AUTH_SECRET = "markie-hosted-invite-fixture-not-a-credential";
process.env.MARKIE_ACCOUNT_IDENTITIES = "1";
process.env.MARKIE_NO_LISTEN = "1";
process.env.RESEND_API_KEY = "synthetic-mail-key";
const messages: string[] = [];
globalThis.fetch = async (input, init) => {
  assert.equal(String(input), "https://api.resend.com/emails");
  messages.push(JSON.parse(String(init?.body)).text);
  return Response.json({ id: "fixture" });
};
writeFileSync(join(dir, "app.html"), '<html><head></head><body><div id="root"></div></body></html>');
const { auth } = await import("./auth.ts");
await (await getMigrations(auth.options)).runMigrations();
const { app } = await import("./index.ts");
const { openDatabase } = await import("./db.ts");
const { addPending, pendingForToken } = await import("./pending.ts");
const db = openDatabase();

const owner = await signUpVerified(app, { name: "Owner", email: "owner@hosted.test" });
const reader = await signUpVerified(app, { name: "Reader", email: "reader@hosted.test" });
const other = await signUpVerified(app, { name: "Other", email: "other@hosted.test" });
acceptSender(reader.id, owner.id);
const alias = "linked@hosted.test";
db.prepare("INSERT INTO account_emails(id,user_id,email_norm,email_display,verified_at,proof_kind) VALUES(?,?,?,?,?,'email-otp')")
  .run(randomUUID(), reader.id, alias, alias, Date.now());
const content = "Private hosted text";
const json = { "content-type": "application/json", origin: "http://localhost:3000" };
const asOwner = { ...json, authorization: `Bearer ${owner.token}` };
async function createDoc() {
  const id = randomUUID();
  const created = await app.request(`/api/docs/${id}`, {
    method: "PUT", headers: asOwner,
    body: JSON.stringify({ content, hash: createHash("sha256").update(content).digest("hex"), name: "Shared.md", baseVersion: 0 }),
  });
  assert.equal(created.status, 200);
  return id;
}
const get = (id: string, token: string) => app.request(`/api/docs/${id}`, { headers: { authorization: `Bearer ${token}` } });

test("a docs-host invite consults the API cookie once and returns without its token", async () => {
  const id = await createDoc();
  const token = addPending(id, alias, "viewer", owner.id);
  const path = `/d/${id}?k=${token}`;
  const nav = { "sec-fetch-mode": "navigate" };
  const proxy = { ...nav, "x-forwarded-host": "docs.markie.test" };
  for (const headers of [proxy, { ...nav, "x-vercel-id": "iad::test" }]) {
    const first = await app.request(API + path + "&next=https://unrelated.test", { headers });
    assert.equal(first.status, 302);
    const destination = API + path + "&checked=1";
    assert.equal(first.headers.get("location"), destination);
    assert.equal(first.headers.get("cache-control"), "private, no-store");
    assert.equal(first.headers.get("referrer-policy"), "no-referrer");
    assert.equal(await first.text(), "");
    const terminal = await app.request(destination, { headers });
    assert.equal(terminal.status, 401, "even a misconfigured proxy can only redirect once");
    assert.equal(terminal.headers.get("location"), null);
  }
  for (const [url, headers] of [[API + path, nav], [API + path + "&view=1", proxy]] as const) {
    const out = await app.request(url, { headers });
    assert.equal(out.status, 401);
    assert.equal(out.headers.get("location"), null);
    const notice = await out.text();
    assert.ok(notice.includes(alias));
    assert.ok(!notice.includes(content));
  }
  const wrong = await app.request(API + path, { headers: { ...nav, authorization: `Bearer ${other.token}` } });
  assert.equal(wrong.status, 403);
  assert.ok(!(await wrong.text()).includes(content));
  assert.ok(pendingForToken(token));

  const login = await app.request("/api/auth/sign-in/email", {
    method: "POST", headers: json, body: JSON.stringify({ email: reader.email, password: "password-123" }),
  });
  const cookie = login.headers.getSetCookie().map(c => c.split(";")[0]).join("; ");
  assert.match(cookie, /session_token/);
  const opened = await app.request(API + path + "&checked=1", { headers: { ...nav, cookie } });
  assert.equal(opened.headers.get("location"), `${DOCS}/d/${id}`);
  const shell = await app.request(`${API}/d/${id}`, { headers: proxy });
  assert.equal(shell.status, 200);
  assert.equal(shell.headers.get("location"), null);
  assert.equal((await (await get(id, reader.token)).json()).doc.role, "viewer");
});

test("only a live pending invitation on the configured docs host makes the browser hand-off", async () => {
  const id = await createDoc();
  const token = addPending(id, alias, "viewer", owner.id);
  const url = `${API}/d/${id}?k=${token}`;
  const headers = { "sec-fetch-mode": "navigate", "x-forwarded-host": "docs.markie.test" };
  for (const extra of [{ "sec-fetch-mode": "cors" }, { "x-forwarded-host": "other.test" }]) {
    const response = await app.request(url, { headers: { ...headers, ...extra } });
    assert.equal(response.status, 401);
    assert.equal(response.headers.get("location"), null);
  }
  const withdrawn = await app.request(`/api/docs/${id}/shares/${encodeURIComponent(alias)}`, { method: "DELETE", headers: asOwner });
  assert.equal(withdrawn.status, 200);
  const gone = await app.request(url, { headers });
  assert.equal(gone.headers.get("location"), null);
  assert.ok(!(await gone.text()).includes(alias));
  assert.equal((await get(id, reader.token)).status, 404);
});

test("a single document read claims its verified aliases only, not other invitations or senders", async () => {
  const id = await createDoc(), unrelated = await createDoc();
  const first = addPending(id, alias, "viewer", owner.id);
  const second = addPending(unrelated, reader.email, "editor", owner.id);
  assert.equal((await get(id, other.token)).status, 404);
  assert.ok(pendingForToken(first));
  const response = await get(id, reader.token);
  assert.equal(response.status, 200);
  assert.equal((await response.json()).doc.role, "viewer");
  assert.equal(pendingForToken(first), null);
  assert.ok(pendingForToken(second));
  assert.equal((await app.request(`/api/docs/${id}/shares/${reader.id}`, { method: "DELETE", headers: asOwner })).status, 200);
  assert.equal((await get(id, reader.token)).status, 404);
  const waiting = addPending(id, other.email, "editor", owner.id);
  assert.equal((await get(id, other.token)).status, 404);
  assert.equal(pendingForToken(waiting), null);
  assert.ok(db.prepare("SELECT 1 FROM share_requests WHERE doc_id=? AND recipient_id=?").get(id, other.id));
});

test("returning from sign-in with an unaccepted sender opens the web approval, never the content", async () => {
  const id = await createDoc();
  const token = addPending(id, other.email, "viewer", owner.id);
  const headers = { authorization: `Bearer ${other.token}`, "sec-fetch-mode": "navigate" };
  const url = `${API}/d/${id}`;
  for (const path of [url + "?k=" + token, url]) {
    const response = await app.request(path, { headers });
    assert.equal(response.status, 302);
    assert.equal(response.headers.get("location"), `${DOCS}/d/${id}`);
    assert.equal(await response.text(), "");
  }
  const scriptless = await app.request(url + "?view=1", { headers });
  assert.equal(scriptless.status, 403);
  assert.match(await scriptless.text(), /Accept this person/);
  assert.equal((await get(id, other.token)).status, 404);
  const path = `/api/people/requests?docId=${id}`;
  const own = await (await app.request(path, { headers })).json();
  assert.deepEqual(own.requests.map((r: { docId: string }) => r.docId), [id]);
  const stranger = await app.request(path, { headers: { authorization: `Bearer ${reader.token}` } });
  assert.deepEqual(await stranger.json(), { requests: [], count: 0 });
});

test("member mail identifies the account without requiring its primary mailbox", async () => {
  const id = await createDoc();
  const response = await app.request(`/api/docs/${id}/shares`, {
    method: "POST", headers: asOwner, body: JSON.stringify({ email: alias, role: "viewer" }),
  });
  assert.equal(response.status, 200);
  assert.ok(messages.at(-1)?.includes(reader.email));
  assert.match(messages.at(-1)!, /verified email/i);
});
