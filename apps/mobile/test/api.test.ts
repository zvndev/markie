import { describe, expect, it, vi } from "vitest";
import { ApiError, createApiClient, documentErrorCopy, retryAfterSeconds, waitWords } from "../src/lib/api";
import { NetworkError, type HttpRequest, type HttpResponse, type HttpTransport } from "../src/lib/http";

const ORIGIN = "https://api.markiedocs.com";
const TOKEN = "tok_aaaaaaaaaaaaaaaaaaaaaaaa";

function fake(handler: (req: HttpRequest) => Partial<HttpResponse> & { json?: unknown }) {
  const calls: HttpRequest[] = [];
  const transport: HttpTransport = async (req) => {
    calls.push(req);
    const out = handler(req);
    return { status: out.status ?? 200, headers: out.headers ?? {}, text: out.text ?? (out.json === undefined ? "" : JSON.stringify(out.json)), ...(out.bytes ? { bytes: out.bytes } : {}) };
  };
  return { transport, calls };
}

const recentItem = {
  id: "doc-1", name: "Plan.wd", format: "darkmown",
  createdAt: "2026-10-24T10:00:00.000Z", updatedAt: "2026-10-25T10:00:00.000Z",
  origin: { kind: "agent", agent: "Claude Code" },
  shared: false, role: "owner", sharedBy: null,
  privateLink: "https://api.markiedocs.com/d/doc-1",
};

describe("api client: sign in", () => {
  it("sends the code as a sign-in OTP, without a token", async () => {
    const { transport, calls } = fake(() => ({ json: { success: true } }));
    await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).sendCode("me@example.com");
    expect(calls[0]).toMatchObject({ method: "POST", url: `${ORIGIN}/api/auth/email-otp/send-verification-otp`, body: { email: "me@example.com", type: "sign-in" } });
    expect(calls[0].headers?.authorization).toBeUndefined();
  });

  it("takes the session token from set-auth-token", async () => {
    const { transport, calls } = fake(() => ({ headers: { "set-auth-token": TOKEN }, json: { token: "ignored-body-token-xxxxxx", user: { id: "u1", email: "me@example.com", name: "Me" } } }));
    const result = await createApiClient({ origin: ORIGIN, transport }).verifyCode("me@example.com", "123456");
    expect(calls[0]).toMatchObject({ url: `${ORIGIN}/api/auth/sign-in/email-otp`, body: { email: "me@example.com", otp: "123456" } });
    expect(result.token).toBe(TOKEN);
    expect(result.user).toEqual({ id: "u1", email: "me@example.com", name: "Me" });
  });

  it("signs in with a password through the server's own route, without a token", async () => {
    const { transport, calls } = fake(() => ({ headers: { "set-auth-token": TOKEN }, json: { token: "ignored-body-token-xxxxxx", user: { id: "u1", email: "me@example.com", name: "Me" } } }));
    const result = await createApiClient({ origin: ORIGIN, transport, getToken: () => "old_token_aaaaaaaaaaaaaaaa" }).signInPassword("me@example.com", "hunter2-hunter2");
    expect(calls[0]).toMatchObject({ method: "POST", url: `${ORIGIN}/api/auth/sign-in/email`, body: { email: "me@example.com", password: "hunter2-hunter2" } });
    expect(calls[0].headers?.authorization).toBeUndefined();
    expect(result).toEqual({ token: TOKEN, user: { id: "u1", email: "me@example.com", name: "Me" } });
  });

  it("says what a refused password sign-in means, and points at the email code", async () => {
    const client = (status: number, json: unknown) => createApiClient({ origin: ORIGIN, transport: fake(() => ({ status, json })).transport });
    await expect(client(401, { code: "INVALID_EMAIL_OR_PASSWORD", message: "Invalid email or password" }).signInPassword("me@example.com", "wrong"))
      .rejects.toThrow("That email and password don't match. If you never set a password, sign in with an email code.");
    await expect(client(403, { code: "EMAIL_NOT_VERIFIED", message: "Email not verified" }).signInPassword("me@example.com", "right"))
      .rejects.toThrow("This email hasn't been confirmed yet. Sign in with an email code to confirm it.");
    await expect(client(429, {}).signInPassword("me@example.com", "x")).rejects.toThrow("Too many attempts. Wait a minute and try again.");
    // A server that says how long (Retry-After, server/src/retry-after.ts) is quoted.
    const limited = createApiClient({ origin: ORIGIN, transport: fake(() => ({ status: 429, headers: { "retry-after": "42" }, json: { message: "Too many requests. Please try again later." } })).transport });
    await expect(limited.signInPassword("me@example.com", "x")).rejects.toThrow("Too many attempts. Try again in 42 seconds.");
    await expect(limited.sendCode("me@example.com")).rejects.toMatchObject({ status: 429, retryAfter: 42, message: "Too many attempts. Try again in 42 seconds." });
    await expect(limited.verifyCode("me@example.com", "123456")).rejects.toThrow("Too many attempts. Try again in 42 seconds.");
    await expect(limited.recent()).rejects.toThrow("Too many requests. Try again in 42 seconds.");
    await expect(client(200, { user: { email: "me@example.com" } }).signInPassword("me@example.com", "x")).rejects.toMatchObject({ status: 502 });
  });

  it("falls back to the body token, and refuses an answer with no usable token", async () => {
    const body = fake(() => ({ json: { token: TOKEN, user: { email: "me@example.com" } } }));
    expect((await createApiClient({ origin: ORIGIN, transport: body.transport }).verifyCode("me@example.com", "123456")).token).toBe(TOKEN);
    const none = fake(() => ({ json: { user: { email: "me@example.com" } } }));
    await expect(createApiClient({ origin: ORIGIN, transport: none.transport }).verifyCode("me@example.com", "123456")).rejects.toMatchObject({ status: 502 });
    const junk = fake(() => ({ headers: { "set-auth-token": "has spaces\nand newlines" }, json: {} }));
    await expect(createApiClient({ origin: ORIGIN, transport: junk.transport }).verifyCode("me@example.com", "123456")).rejects.toBeInstanceOf(ApiError);
  });

  it("turns a wrong code into a sentence a person can act on", async () => {
    const { transport } = fake(() => ({ status: 400, json: { code: "INVALID_OTP", message: "Invalid OTP" } }));
    await expect(createApiClient({ origin: ORIGIN, transport }).verifyCode("me@example.com", "000000"))
      .rejects.toMatchObject({ status: 400, message: "That code isn't right, or it expired. Send a new one.", serverMessage: "Invalid OTP" });
  });

  it("names an invite-only server instead of a generic failure", async () => {
    const { transport } = fake(() => ({ status: 403, json: { code: "signup_invite_required" } }));
    await expect(createApiClient({ origin: ORIGIN, transport }).verifyCode("new@example.com", "123456"))
      .rejects.toMatchObject({ message: "This server is invite-only. Ask its owner for an invite." });
  });

  it("reports offline when the transport never reached the server", async () => {
    const transport: HttpTransport = async () => { throw new NetworkError(); };
    await expect(createApiClient({ origin: ORIGIN, transport }).sendCode("me@example.com"))
      .rejects.toMatchObject({ status: 0, message: "Can't reach Markie's server. Check your connection." });
  });
});

describe("api client: documents", () => {
  it("lists recent documents with the bearer token, and encodes the cursor", async () => {
    const { transport, calls } = fake(() => ({ json: { docs: [recentItem] } }));
    const api = createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN });
    const docs = await api.recent({ limit: 500, before: "2026-10-25T10:00:00.000Z" });
    expect(calls[0].url).toBe(`${ORIGIN}/api/docs/recent?limit=100&before=2026-10-25T10%3A00%3A00.000Z`);
    expect(calls[0].headers).toEqual({ authorization: `Bearer ${TOKEN}` });
    expect(docs).toEqual([{ ...recentItem, store: "docs", kind: "darkmown", format: "darkmown", origin: { kind: "agent", agent: "Claude Code" } }]);
  });

  it("sends the id alongside the timestamp when continuing through tied rows", async () => {
    const { transport, calls } = fake(() => ({ json: { docs: [] } }));
    await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).recent({ before: recentItem.updatedAt, beforeId: recentItem.id });
    expect(calls[0].url).toBe(`${ORIGIN}/api/docs/recent?limit=50&before=2026-10-25T10%3A00%3A00.000Z&beforeId=doc-1`);
  });

  it("drops malformed rows instead of trusting them", async () => {
    const { transport } = fake(() => ({ json: { docs: [recentItem, { id: "../etc/passwd", name: "x", updatedAt: recentItem.updatedAt }, { id: "ok", name: 7, updatedAt: "not a date" }, null] } }));
    const docs = await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).recent();
    expect(docs.map((doc) => doc.id)).toEqual(["doc-1"]);
  });

  it("reads one document with format and origin, and never sends an unsafe id", async () => {
    const { transport, calls } = fake(() => ({ json: { doc: { id: "doc-1", name: "Plan.wd", version: 3, content: ":state n = 0", hash: "h", updated_at: "2026-10-25T10:00:00.000Z", format: "darkmown", origin: { kind: "agent", agent: "Codex" } } } }));
    const api = createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN });
    const doc = await api.doc("doc-1");
    expect(calls[0].url).toBe(`${ORIGIN}/api/docs/doc-1`);
    expect(doc).toMatchObject({ id: "doc-1", format: "darkmown", version: 3, content: ":state n = 0", origin: { kind: "agent", agent: "Codex" }, privateLink: "https://markiedocs.com/d/doc-1" });
    await expect(api.doc("../../api/me")).rejects.toMatchObject({ status: 404 });
    expect(calls).toHaveLength(1);
  });

  it("derives the format from the name when the server predates the field", async () => {
    const { transport } = fake(() => ({ json: { doc: { id: "d", name: "notes.log", content: "x", updated_at: "2026-10-25T10:00:00.000Z" } } }));
    expect((await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).doc("d")).format).toBe("text");
  });

  it("explains a document it won't show in plain words, and keeps the server's own words for an error nobody explained", async () => {
    const { transport } = fake(() => ({ status: 404, json: { error: "not found" } }));
    const error = await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).doc("gone").catch((e) => e);
    expect(error).toMatchObject({ status: 404, serverMessage: "not found" });
    expect(documentErrorCopy(error)).toMatchObject({ title: "Document not found", detail: null, signIn: false });
    expect(documentErrorCopy(new ApiError(403, "forbidden", "", "forbidden"))).toMatchObject({ title: "You don't have access", detail: null });
    expect(documentErrorCopy(new ApiError(422, "Something went wrong. Try again.", "", "unsupported format")))
      .toMatchObject({ title: "Couldn't open this document", detail: 'The server said: "unsupported format" (422)' });
    expect(documentErrorCopy(new ApiError(401, "x"))).toMatchObject({ signIn: true });
  });

  it("offers the way back, not a retry, when trying again can't work, and names the server", () => {
    const forbidden = documentErrorCopy(new ApiError(403, "forbidden"), "markie.example.com");
    expect(forbidden).toMatchObject({ retry: false, signIn: false });
    expect(forbidden.body).toContain("markie.example.com");
    expect(forbidden.body).not.toContain("Markie Cloud");
    expect(documentErrorCopy(new ApiError(403, "forbidden")).body).toContain("this server");
    expect(documentErrorCopy(new ApiError(404, "gone"))).toMatchObject({ retry: false });
    expect(documentErrorCopy(new ApiError(0, "offline"))).toMatchObject({ retry: true });
    expect(documentErrorCopy(new ApiError(503, "down"))).toMatchObject({ retry: true });
  });

  it("caps the server sign-out at the time it is given", async () => {
    const { transport, calls } = fake(() => ({ json: { success: true } }));
    await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).signOut({ timeoutMs: 3000 });
    expect(calls[0]).toMatchObject({ method: "POST", url: `${ORIGIN}/api/auth/sign-out`, timeoutMs: 3000 });
    expect(calls[0].headers?.authorization).toBe(`Bearer ${TOKEN}`);
  });

  it("treats a redirect as an error rather than following it with the token", async () => {
    const { transport } = fake(() => ({ status: 302, headers: { location: "https://evil.example/steal" } }));
    await expect(createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).recent()).rejects.toMatchObject({ status: 302 });
  });

  it("stores a rotated token from a successful answer, but not from a failure", async () => {
    const rotated = "tok_bbbbbbbbbbbbbbbbbbbbbbbb";
    const onTokenRotated = vi.fn();
    const ok = fake(() => ({ headers: { "set-auth-token": rotated }, json: { user: { id: "u", email: "a@b.co", name: "" } } }));
    await createApiClient({ origin: ORIGIN, transport: ok.transport, getToken: () => TOKEN, onTokenRotated }).me();
    expect(onTokenRotated).toHaveBeenCalledWith(rotated);
    onTokenRotated.mockClear();
    const failed = fake(() => ({ status: 401, headers: { "set-auth-token": rotated }, json: {} }));
    await createApiClient({ origin: ORIGIN, transport: failed.transport, getToken: () => TOKEN, onTokenRotated }).me().catch(() => undefined);
    expect(onTokenRotated).not.toHaveBeenCalled();
  });

  it("reads a public share without any token, and recovers a Darkmown name", async () => {
    const { transport, calls } = fake(() => ({ text: ":state n = 0", headers: { "content-disposition": "attachment; filename=\"Plan.wd.md\"; filename*=UTF-8''Plan.wd.md" } }));
    const doc = await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).publicDoc("pub_aaaaaaaaaaaaaaaaaaaa");
    expect(calls[0].headers).toEqual({});
    expect(calls[0].url).toBe(`${ORIGIN}/s/pub_aaaaaaaaaaaaaaaaaaaa/raw`);
    expect(doc).toMatchObject({ name: "Plan.wd", format: "darkmown", content: ":state n = 0", publicToken: "pub_aaaaaaaaaaaaaaaaaaaa" });
  });

  it("resolves a document's relative links and ignores junk", async () => {
    const { transport } = fake(() => ({ json: { links: [{ ref: "plan.md", target: "doc-2" }, { ref: "x.md" }, { ref: "y.md", target: "../bad" }] } }));
    const links = await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).docLinks("doc-1");
    expect([...links]).toEqual([["plan.md", "doc-2"]]);
  });
});

describe("api client: a document's own pictures", () => {
  const png = new Uint8Array([0x89, 0x50, 0x4e, 0x47]);

  it("reads a private document's picture from its asset route, with the token, as binary", async () => {
    const { transport, calls } = fake(() => ({ headers: { "content-type": "image/png" }, bytes: png }));
    const blob = await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).asset({ kind: "doc", id: "doc-1" }, "shots/a b.png");
    expect(calls[0]).toMatchObject({ method: "GET", url: `${ORIGIN}/api/docs/doc-1/assets/file?ref=shots%2Fa%20b.png`, responseType: "binary" });
    expect(calls[0].headers?.authorization).toBe(`Bearer ${TOKEN}`);
    expect(blob?.type).toBe("image/png");
    expect(blob?.size).toBe(4);
  });

  it("reads a public share's picture from the share's route, with no token", async () => {
    const { transport, calls } = fake(() => ({ headers: { "content-type": "image/jpeg" }, bytes: png }));
    await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).asset({ kind: "public", token: "pub_aaaaaaaaaaaaaaaaaaaa" }, "a.jpg");
    expect(calls[0].url).toBe(`${ORIGIN}/s/pub_aaaaaaaaaaaaaaaaaaaa/assets?ref=a.jpg`);
    expect(calls[0].headers).toEqual({ range: "bytes=0-19999999" });
  });

  it("asks for at most 20 MB of any picture", async () => {
    const { transport, calls } = fake(() => ({ status: 206, headers: { "content-type": "image/png", "content-range": "bytes 0-3/4" }, bytes: png }));
    const blob = await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).asset({ kind: "doc", id: "doc-1" }, "a.png");
    expect(calls[0].headers).toEqual({ authorization: `Bearer ${TOKEN}`, range: "bytes=0-19999999" });
    expect(blob?.size).toBe(4);
  });

  it("shows a picture whose whole size is exactly the cap", async () => {
    const { transport } = fake(() => ({ status: 206, headers: { "content-type": "image/png", "content-range": "bytes 0-19999999/20000000" }, bytes: new Uint8Array(20_000_000) }));
    expect((await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).asset({ kind: "doc", id: "doc-1" }, "a.png"))?.size).toBe(20_000_000);
  });

  it("refuses a picture the server says is bigger than the cap, without keeping the slice", async () => {
    const { transport } = fake(() => ({ status: 206, headers: { "content-type": "image/png", "content-range": "bytes 0-19999999/95000000" }, bytes: new Uint8Array(20_000_000) }));
    expect(await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).asset({ kind: "doc", id: "doc-1" }, "huge.png")).toBeNull();
  });

  it("refuses a slice that doesn't say how big the whole is", async () => {
    const none = fake(() => ({ status: 206, headers: { "content-type": "image/png" }, bytes: png }));
    expect(await createApiClient({ origin: ORIGIN, transport: none.transport, getToken: () => TOKEN }).asset({ kind: "doc", id: "doc-1" }, "x.png")).toBeNull();
    const unknown = fake(() => ({ status: 206, headers: { "content-type": "image/png", "content-range": "bytes 0-3/*" }, bytes: png }));
    expect(await createApiClient({ origin: ORIGIN, transport: unknown.transport, getToken: () => TOKEN }).asset({ kind: "doc", id: "doc-1" }, "x.png")).toBeNull();
  });

  it("refuses a picture from a server that ignored the range and sent more than the cap", async () => {
    const { transport } = fake(() => ({ status: 200, headers: { "content-type": "image/png" }, bytes: new Uint8Array(20_000_001) }));
    expect(await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).asset({ kind: "doc", id: "doc-1" }, "huge.png").catch((error) => error)).toMatchObject({ status: 413 });
  });

  it("shows a small picture from a server that ignored the range", async () => {
    const { transport } = fake(() => ({ status: 200, headers: { "content-type": "image/png" }, bytes: png }));
    expect((await createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN }).asset({ kind: "doc", id: "doc-1" }, "a.png"))?.size).toBe(4);
  });

  it("shows nothing for a missing picture, a non-image, or a bad id", async () => {
    const missing = fake(() => ({ status: 404, text: "Not found" }));
    expect(await createApiClient({ origin: ORIGIN, transport: missing.transport, getToken: () => TOKEN }).asset({ kind: "doc", id: "doc-1" }, "x.png")).toBeNull();
    const html = fake(() => ({ headers: { "content-type": "text/html" }, bytes: png }));
    expect(await createApiClient({ origin: ORIGIN, transport: html.transport, getToken: () => TOKEN }).asset({ kind: "doc", id: "doc-1" }, "x.png")).toBeNull();
    const never = fake(() => ({ headers: { "content-type": "image/png" }, bytes: png }));
    expect(await createApiClient({ origin: ORIGIN, transport: never.transport, getToken: () => TOKEN }).asset({ kind: "doc", id: "../etc" }, "x.png")).toBeNull();
    expect(never.calls).toHaveLength(0);
  });
});

describe("api client: requests to share (server/src/share-people.ts)", () => {
  const request = { docId: "doc-1", name: "Plan.md", kind: "doc", role: "editor", createdAt: "2026-11-15T10:00:00.000Z", sender: { id: "olive", name: "Olive", email: "olive@markie.test" } };

  it("lists requests, dropping any entry it can't read", async () => {
    const { transport, calls } = fake(() => ({ json: { requests: [request, { ...request, docId: "../x" }, { docId: "d2" }, null], count: 4 } }));
    const api = createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN });
    expect(await api.shareRequests()).toEqual({ requests: [{ docId: "doc-1", name: "Plan.md", kind: "doc", sender: { id: "olive", name: "Olive", email: "olive@markie.test" } }], count: 4 });
    expect(calls[0]).toMatchObject({ method: "GET", url: `${ORIGIN}/api/people/requests` });
    expect(calls[0].headers?.authorization).toBe(`Bearer ${TOKEN}`);
  });

  it("accepts and blocks by sender, declines by document", async () => {
    const { transport, calls } = fake(() => ({ json: { ok: true } }));
    const api = createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN });
    await api.acceptSender("olive");
    await api.declineRequest("doc-1");
    await api.blockSender("olive");
    expect(calls.map((c) => `${c.method} ${c.url}`)).toEqual([
      `POST ${ORIGIN}/api/people/olive/accept`,
      `POST ${ORIGIN}/api/people/requests/doc-1/decline`,
      `POST ${ORIGIN}/api/people/olive/block`,
    ]);
    await expect(api.acceptSender("../../admin")).rejects.toMatchObject({ status: 404 });
  });

  it("says when a share became a request, and marks a member who has not accepted yet", async () => {
    const { transport } = fake((req) => req.method === "POST"
      ? { json: { ok: true, status: "requested" } }
      : { json: { shares: [{ user_id: "bob", email: "bob@markie.test", name: "Bob", role: "editor", waiting: true }] } });
    const api = createApiClient({ origin: ORIGIN, transport, getToken: () => TOKEN });
    expect(await api.addShare("doc-1", "bob@markie.test", "editor")).toBe("requested");
    expect((await api.shares("doc-1"))[0]).toMatchObject({ userId: "bob", pending: false, waiting: true });
  });
});

describe("how long to wait after a 429", () => {
  it("reads whole seconds and nothing else", () => {
    expect(retryAfterSeconds({ "retry-after": "30" })).toBe(30);
    expect(retryAfterSeconds({ "retry-after": " 7 " })).toBe(7);
    expect(retryAfterSeconds({ "retry-after": "999999" })).toBe(3600);
    // An older server sends none; a date is measured against a clock we don't trust.
    for (const none of [{}, { "retry-after": "" }, { "retry-after": "0" }, { "retry-after": "-5" }, { "retry-after": "Wed, 21 Oct 2026 07:28:00 GMT" }, { "retry-after": "1.5" }, { "x-retry-after": "9" }]) {
      expect(retryAfterSeconds(none as Record<string, string>)).toBeNull();
    }
  });

  it("says it in plain words", () => {
    expect(waitWords(null)).toBe("Wait a minute and try again.");
    expect(waitWords(1)).toBe("Try again in 1 second.");
    expect(waitWords(45)).toBe("Try again in 45 seconds.");
    expect(waitWords(120)).toBe("Try again in 2 minutes.");
    expect(waitWords(601)).toBe("Try again in 11 minutes.");
  });
});
