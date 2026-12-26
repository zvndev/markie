// Thin client for the Markie API (better-auth REST endpoints).
// Sessions use bearer tokens; the token is mirrored to the Electron main
// process (sync engine) whenever it changes.
import { getElectronAPI } from "@/lib/electron";
import { createAuthState } from "@/lib/auth-state";
import { CLOUD_ALIASES, CLOUD_ORIGIN, canonicalCloudOrigin, isCloudOrigin } from "@/lib/cloud-origin";
import { COLLAB_SCHEMA_VERSION, type CollabTicketAnswer } from "@/lib/collab";

export interface MarkieUser {
  id: string;
  email: string;
  name: string;
}

const SERVER_KEY = "markie.server.v1";
// Markie Cloud (electron/cloud-origin.json). Its old Railway address reads
// as this wherever it was stored.
export const DEFAULT_SERVER = CLOUD_ORIGIN;
let sessionEpoch = 0;
function accountSessionChanged(): void {
  sessionEpoch++;
  if (typeof window !== "undefined") window.dispatchEvent(new Event("markie:account-session-change"));
}

// The Markie web app (src/web), served by the server itself at /app. There the
// server is the page's own origin, and the session is the one the web sign-in
// put in this browser's cookie (server/src/web-signin.ts). Its token is read
// from that session once at boot and held in memory only, so the API clients
// below, the share dialog, comments and collab tickets all work unchanged.
// Nothing in the desktop or the phone app ever sets this.
interface WebSession { origin: string; token: string | null; binding: PrincipalBinding | null; collabBase: string | null }
let webSession: WebSession | null = null;

export function getServerURL(): string {
  if (webSession) return webSession.origin;
  const privateOrigin = getElectronAPI()?.privateReleaseAuthOrigin;
  if (privateOrigin === DEFAULT_SERVER) return DEFAULT_SERVER;
  try {
    return canonicalCloudOrigin(localStorage.getItem(SERVER_KEY)) ?? DEFAULT_SERVER;
  } catch {
    return DEFAULT_SERVER;
  }
}

export function setServerURL(url: string): void {
  if (webSession) return;
  if (getElectronAPI()?.privateReleaseAuthOrigin === DEFAULT_SERVER) return;
  const before = getServerURL();
  try {
    localStorage.setItem(SERVER_KEY, url.replace(/\/$/, ""));
  } catch {
    // storage unavailable — keep default
  }
  // An account was confirmed by one server; another server has not said
  // whose this token is, so the answer goes with the old address.
  if (getServerURL() !== before) {
    principal = null;
    writeBinding(null);
    pushSyncConfig();
    accountSessionChanged();
  }
}

// y-websocket appends "/<roomname>" to this base; the server matches /collab/:docId
export function collabWsBase(): string {
  // The web app may be served through a website that cannot proxy a
  // websocket, so its page names the server's own socket address.
  if (webSession?.collabBase) return webSession.collabBase;
  return `${getServerURL().replace(/^http/, "ws")}/collab`;
}

const TOKEN_KEY = "markie.token.v1";
let privateToken: string | null = null;
let privateBinding: PrincipalBinding | null = null;
const usesPrivateCredential = () => getElectronAPI()?.privateReleaseAuthOrigin === DEFAULT_SERVER;

export function getAuthToken(): string | null {
  return getToken();
}

// Store a token that arrived out-of-band (e.g. the Google deep-link bridge).
export function adoptAuthToken(token: string): void {
  setToken(token);
}

function getToken(): string | null {
  if (webSession) return webSession.token;
  if (usesPrivateCredential()) return privateToken;
  try {
    return localStorage.getItem(TOKEN_KEY);
  } catch {
    return null;
  }
}

function setToken(token: string | null): void {
  const before = getToken();
  if (webSession) webSession.token = token;
  else if (usesPrivateCredential()) {
    privateToken = token;
    // This bootstrap IPC remains available after expiry, unlike ordinary sync IPC.
    // Forget native enrollment even when the server's sign-out request is offline.
    if (!token) void getElectronAPI()?.privateReleaseLock?.().catch(() => {});
  }
  else try {
    if (token) localStorage.setItem(TOKEN_KEY, token);
    else localStorage.removeItem(TOKEN_KEY);
  } catch {
    // storage unavailable
  }
  // The principal was confirmed for the token before this one. A different
  // token is a different session, whether or not anyone signed out in
  // between, so the answer goes here and main hears in the same push; a push
  // that paired the new token with the old account is how one account's
  // remembered roles came to speak for another. me() sets it again once the
  // server says who this token belongs to. No token at all is a sign-out.
  if (!token || token !== before) {
    principal = null;
    writeBinding(null);
  }
  pushSyncConfig();
  if (!token || token !== before) accountSessionChanged();
}

// The confirmed account, kept beside the token it was confirmed for, so a
// launch with no network still knows whose remembered roles this device
// holds: without it every one of them was refused for the length of the
// outage, and the Cloud page had nothing to file. The token is already in
// storage under TOKEN_KEY, so this adds no new secret.
const PRINCIPAL_KEY = "markie.auth.principal.v1";

interface PrincipalBinding {
  token: string;
  // The server that confirmed it. The same token string offered to another
  // address is not the same session, whatever that server ends up saying.
  serverURL: string;
  userId: string;
}

function readBinding(): PrincipalBinding | null {
  if (webSession) return webSession.binding;
  if (usesPrivateCredential()) return privateBinding;
  try {
    const raw = localStorage.getItem(PRINCIPAL_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<PrincipalBinding> | null;
    // A confirmation by Markie Cloud under its old address is Markie Cloud's.
    return parsed &&
      typeof parsed.token === "string" &&
      typeof parsed.serverURL === "string" &&
      typeof parsed.userId === "string"
      ? { token: parsed.token, serverURL: canonicalCloudOrigin(parsed.serverURL), userId: parsed.userId }
      : null;
  } catch {
    return null;
  }
}

function writeBinding(binding: PrincipalBinding | null): void {
  if (webSession) { webSession.binding = binding; return; }
  if (usesPrivateCredential()) { privateBinding = binding; return; }
  try {
    if (binding) localStorage.setItem(PRINCIPAL_KEY, JSON.stringify(binding));
    else localStorage.removeItem(PRINCIPAL_KEY);
  } catch {
    // storage unavailable
  }
}

// The account from the last launch, when it was confirmed for exactly the
// token in storage now, by exactly the server in storage now. A binding for
// any other token or server is stale and dropped.
function restorePrincipal(): string | null {
  const bound = readBinding();
  // A binding that cannot be read is not kept around either.
  if (!bound || bound.token !== getToken() || bound.serverURL !== getServerURL()) {
    writeBinding(null);
    return null;
  }
  return bound.userId;
}

// Who the token belongs to, as the session store last confirmed. It lives here
// because pushSyncConfig is called from places that do not have the user in
// hand, and main needs the two together: a token with no principal cannot say
// whose remembered roles it is reading.
/**
 * The free-text "Markie server URL" field is gone. What it left behind is
 * sorted out once, at launch:
 *  - nothing stored, or Markie Cloud under any of its addresses: the token
 *    already sits in Markie Cloud's entry, the primary slot, so nothing
 *    moves and nobody notices.
 *  - localhost in a dev build: left alone, it is a developer's override.
 *  - any other address: the token was that server's, never Markie Cloud's,
 *    so it moves under that server's own key, and the primary slot goes back
 *    to Markie Cloud. It is used again only once the user adds that server in
 *    Settings > Servers: an address typed into a text field years ago is not
 *    something this app now trusts on its own.
 */
export function migrateLegacyServer(opts: { allowDev?: boolean } = {}): boolean {
  if (getElectronAPI()?.privateReleaseAuthOrigin) return false;
  const read = (key: string) => {
    try {
      return localStorage.getItem(key);
    } catch {
      return null;
    }
  };
  const write = (key: string, value: string | null) => {
    if (value) localStorage.setItem(key, value);
    else localStorage.removeItem(key);
  };
  const raw = read(SERVER_KEY);
  if (raw === null) return false;
  let origin: string | null = null;
  try {
    origin = new URL(raw).origin;
  } catch {
    origin = null;
  }
  if (origin && /^https?:\/\/(localhost|127\.0\.0\.1)(:\d+)?$/.test(origin) && opts.allowDev) return false;
  try {
  if (origin && origin !== "null" && !isCloudOrigin(origin)) {
    const token = read(TOKEN_KEY);
    if (token) write(`${TOKEN_KEY}@${origin}`, token);
    try {
      const parsed = JSON.parse(read(PRINCIPAL_KEY) ?? "null") as Partial<PrincipalBinding> | null;
      if (parsed && typeof parsed.token === "string" && typeof parsed.userId === "string") {
        write(`${PRINCIPAL_KEY}@${origin}`, JSON.stringify({ token: parsed.token, serverURL: origin, userId: parsed.userId }));
      }
    } catch {
      // an unreadable binding is simply not carried over
    }
    write(TOKEN_KEY, null);
    write(PRINCIPAL_KEY, null);
  }
  write(SERVER_KEY, null);
  } catch {
    // storage unavailable; try again next launch
    return false;
  }
  return true;
}

/**
 * Markie Cloud moved from its Railway hostname to api.markiedocs.com. The
 * primary slot carries no origin, so a Cloud session there is untouched. A
 * session filed under the old address as a server of its own (a dev build
 * pointed at localhost keeps Cloud there) moves to the new address once, so
 * it is found where every lookup now goes. An entry already at the new
 * address wins; the old one is dropped either way.
 */
export function migrateCloudAliasSessions(): boolean {
  let moved = false;
  try {
    for (const alias of CLOUD_ALIASES) {
      const oldToken = localStorage.getItem(`${TOKEN_KEY}@${alias}`);
      const oldBinding = localStorage.getItem(`${PRINCIPAL_KEY}@${alias}`);
      if (oldToken === null && oldBinding === null) continue;
      const newTokenKey = `${TOKEN_KEY}@${DEFAULT_SERVER}`;
      const newBindingKey = `${PRINCIPAL_KEY}@${DEFAULT_SERVER}`;
      if (oldToken && localStorage.getItem(newTokenKey) === null) {
        localStorage.setItem(newTokenKey, oldToken);
        try {
          const parsed = JSON.parse(oldBinding ?? "null") as Partial<PrincipalBinding> | null;
          if (parsed && parsed.token === oldToken && typeof parsed.userId === "string") {
            localStorage.setItem(newBindingKey, JSON.stringify({ token: oldToken, serverURL: DEFAULT_SERVER, userId: parsed.userId }));
          }
        } catch {
          // an unreadable binding is simply not carried over
        }
      }
      localStorage.removeItem(`${TOKEN_KEY}@${alias}`);
      localStorage.removeItem(`${PRINCIPAL_KEY}@${alias}`);
      moved = true;
    }
  } catch {
    // storage unavailable; try again next launch
  }
  return moved;
}

// Before anything reads the session: a launch after the server field went
// away must not read the old server's token as Markie Cloud's.
migrateLegacyServer({ allowDev: import.meta.env?.DEV === true });
migrateCloudAliasSessions();

let principal: string | null = restorePrincipal();

/**
 * Switch this renderer to the web app's session: `origin` is the page's own
 * origin and `token` the cookie session's token, read from the server by the
 * web app's boot (src/web/session.ts). Nothing is written to storage.
 */
export function startWebSession(origin: string, token: string, collabBase: string | null = null): void {
  webSession = { origin: origin.replace(/\/+$/, ""), token, binding: null, collabBase };
  principal = null;
  accountSessionChanged();
}

/** Whether this renderer is the web app, talking to its own origin. */
export function inWebSession(): boolean {
  return webSession !== null;
}

/** Read-only proof that the current token was confirmed by this exact server. */
export function getConfirmedAuthIdentity(): { userId: string; serverURL: string } | null {
  const binding = readBinding();
  return binding && binding.userId === principal && binding.token === getAuthToken() && binding.serverURL === getServerURL()
    ? { userId: binding.userId, serverURL: binding.serverURL } : null;
}

// Set from `me()` below and nowhere else, because that is the one call where
// the server says who is signed in. A probe that failed says nothing about
// that, and letting it erase the answer would throw away the evidence the
// offline path depends on the moment the wifi drops. Signing out clears the
// token, and setToken clears this with it.
function confirmPrincipal(token: string, serverURL: string, userId: string): void {
  writeBinding({ token, serverURL, userId });
  if (principal === userId) return;
  principal = userId;
  pushSyncConfig();
  accountSessionChanged();
}

// The token main was last told about in this session. Main refuses a user
// named in the same push as a token it has not seen, because that push cannot
// prove the user was confirmed for it (see setConfig in electron/sync.js). So
// a new token goes alone first and the account follows under it. Main's own
// record starts empty, the same as this.
let lastPushedToken: string | null = null;

// Mirror the current token + server URL into the main-process sync engine.
export function pushSyncConfig(): void {
  const bridge = getElectronAPI();
  if (!bridge?.syncConfig) return;
  const token = getToken();
  const serverURL = getServerURL();
  if (token !== lastPushedToken) {
    lastPushedToken = token;
    void bridge.syncConfig({ token, serverURL, userId: null });
    if (!principal) return;
  }
  void bridge.syncConfig({ token, serverURL, userId: principal });
}

async function api<T>(
  path: string,
  init?: RequestInit
): Promise<{ ok: boolean; status: number; data: T | null }> {
  try {
    const token = getToken();
    const serverURL = getServerURL(), epoch = sessionEpoch;
    const res = await fetch(`${serverURL}${path}`, {
      ...init,
      headers: {
        "Content-Type": "application/json",
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
        ...(init?.headers ?? {}),
      },
    });
    if (epoch !== sessionEpoch || token !== getToken() || serverURL !== getServerURL()) return { ok: false, status: 0, data: null };
    // better-auth's bearer plugin returns the session token on auth responses
    const newToken = res.headers.get("set-auth-token");
    if (res.ok && newToken && epoch === sessionEpoch && token === getToken() && serverURL === getServerURL()) setToken(newToken);
    const data = (await res.json().catch(() => null)) as T | null;
    return { ok: res.ok, status: res.status, data };
  } catch {
    return { ok: false, status: 0, data: null };
  }
}

export interface AuthResult {
  token: string | null;
  user: MarkieUser;
}

// Failures carry a machine-readable reason alongside the message. Reading it
// off an unknown body keeps the success types honest about what they describe.
export function authFailureCode(data: unknown): string {
  const code = (data as { code?: unknown } | null)?.code;
  return typeof code === "string" ? code : "";
}

interface CodeFlow {
  kind: "legacy" | "identity"; email: string; serverURL: string; token: string | null; epoch: number;
  challengeId?: string; flowId?: string;
}
let codeFlow: CodeFlow | null = null;
let codeRequest = 0;
const currentCodeFlow = (flow: CodeFlow) => flow.serverURL === getServerURL() && flow.token === getToken() && flow.epoch === sessionEpoch;
const codeFailure = (status = 0) => ({ ok: false, status, data: null });
async function codeJson(response: Response): Promise<Record<string, unknown> | null> {
  if (Number(response.headers.get("content-length")) > 8192 || !response.body) return null;
  const reader = response.body.getReader(), chunks: Uint8Array[] = []; let size = 0;
  try {
    for (;;) { const chunk = await reader.read(); if (chunk.done) break; size += chunk.value.length; if (size > 8192) { await reader.cancel(); return null; } chunks.push(chunk.value); }
    const bytes = new Uint8Array(size); let offset = 0; for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.length; }
    const parsed: unknown = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed as Record<string, unknown> : null;
  } catch { return null; } finally { reader.releaseLock(); }
}
function codeFetch(serverURL: string, path: string, data?: unknown): Promise<Response> {
  return fetch(`${serverURL}${path}`, { method: data === undefined ? "GET" : "POST", credentials: "omit", redirect: "error", cache: "no-store", headers: { "content-type": "application/json" }, ...(data === undefined ? {} : { body: JSON.stringify(data) }) });
}

export const authClient = {
  health: () => api<{ ok: boolean }>("/health"),

  me: async (): Promise<MarkieUser | null> => {
    // The answer is about the token that asked. When the session has moved
    // to another token, or another server, by the time it lands, it describes
    // a session this app no longer has, and publishing it would pair the old
    // account with the new token in main. The auth store's ticket check sits
    // above this and discards the answer too; this is the layer that keeps
    // main honest, since the push used to happen before that check.
    const asked = { token: getToken(), serverURL: getServerURL() };
    const res = await api<{ user: MarkieUser | null }>("/api/me");
    if (getToken() !== asked.token || getServerURL() !== asked.serverURL) return null;
    const user = res.data?.user ?? null;
    // Main remembers what the server said about each document, and a role
    // means nothing without the account it was said to. This answer is the
    // only place the account is confirmed, so it is where main is told, and
    // where the account is kept for the next launch.
    if (user && asked.token) confirmPrincipal(asked.token, asked.serverURL, user.id);
    return user;
  },

  // `token` is how the server says whether a session actually exists. Under
  // email verification a signup succeeds and hands back `token: null`: the
  // account is made, but nothing is signed in until the address is proven.
  signUpEmail: (email: string, password: string, name: string) =>
    api<AuthResult>("/api/auth/sign-up/email", {
      method: "POST",
      body: JSON.stringify({ email, password, name }),
    }),

  signInEmail: (email: string, password: string) =>
    api<AuthResult>("/api/auth/sign-in/email", {
      method: "POST",
      body: JSON.stringify({ email, password }),
    }),

  // Signing in with a code. The server treats this as the reclaim path: if the
  // account behind the address was never proven, everything it accrued while
  // unproven (a password, a linked provider, open sessions) is revoked before
  // the session is minted, so registering somebody else's address buys nothing
  // once the real owner asks for a code. Use this when the caller is holding
  // nothing but the address.
  sendOTP: async (email: string) => {
    const request = ++codeRequest;
    codeFlow = null;
    const flow: CodeFlow = { kind: "identity", email: email.trim().toLowerCase(), serverURL: getServerURL(), token: getToken(), epoch: sessionEpoch };
    try {
      const capability = await codeFetch(flow.serverURL, "/api/account/capabilities");
      if (!currentCodeFlow(flow) || request !== codeRequest) return codeFailure();
      if (capability.status === 404) {
        flow.kind = "legacy";
        const result = await api<{ success: boolean }>("/api/auth/email-otp/send-verification-otp", { method: "POST", body: JSON.stringify({ email, type: "sign-in" }) });
        if (!currentCodeFlow(flow) || request !== codeRequest) return codeFailure();
        if (result.ok) codeFlow = flow;
        return result;
      }
      const advertised = await codeJson(capability);
      if (!capability.ok || advertised?.verifiedIdentities !== true) return codeFailure(capability.ok ? 503 : capability.status);
      if (!currentCodeFlow(flow) || request !== codeRequest) return codeFailure();
      const response = await codeFetch(flow.serverURL, "/api/account/identities/sign-in/start", { email: flow.email });
      const data = await codeJson(response);
      if (!currentCodeFlow(flow) || request !== codeRequest) return codeFailure();
      if (!response.ok) return codeFailure(response.status);
      if (typeof data?.challengeId !== "string" || !/^[A-Za-z0-9_-]{1,128}$/.test(data.challengeId) || typeof data.flowId !== "string" || !/^[A-Za-z0-9_-]{43}$/.test(data.flowId)) return codeFailure(503);
      codeFlow = { ...flow, challengeId: data.challengeId, flowId: data.flowId };
      return { ok: true, status: response.status, data: { success: true } };
    } catch { return codeFailure(); }
  },

  verifyOTP: async (email: string, otp: string) => {
    const flow = codeFlow;
    if (!flow || flow.email !== email.trim().toLowerCase() || !currentCodeFlow(flow)) return codeFailure(400);
    if (flow.kind === "legacy") return api<{ user: MarkieUser }>("/api/auth/sign-in/email-otp", { method: "POST", body: JSON.stringify({ email, otp }) });
    try {
      const response = await codeFetch(flow.serverURL, "/api/account/identities/sign-in/verify", { challengeId: flow.challengeId, flowId: flow.flowId, code: otp });
      const data = await codeJson(response);
      if (codeFlow !== flow || !currentCodeFlow(flow)) return codeFailure();
      if (!response.ok) return codeFailure(response.status);
      const token = data?.token;
      if (typeof token !== "string" || token.length < 1 || token.length > 4096) return codeFailure(503);
      codeFlow = null;
      setToken(token);
      const user = await authClient.me();
      if (!user || getToken() !== token || getServerURL() !== flow.serverURL) return codeFailure();
      return { ok: true, status: response.status, data: { user } };
    } catch { return codeFailure(); }
  },

  // Confirming an address the caller already holds the password for: a fresh
  // signup, or a sign-in the server refused only because the address was never
  // proven. Same code in the mailbox, different route, and the difference is
  // that this one proves the address without revoking anything. The server
  // signs the user in on success (autoSignInAfterVerification), so the token
  // comes back on the same response.
  sendVerificationCode: (email: string) =>
    api<{ success: boolean }>("/api/auth/email-otp/send-verification-otp", {
      method: "POST",
      body: JSON.stringify({ email, type: "email-verification" }),
    }),

  verifyEmail: (email: string, otp: string) =>
    api<{ status: boolean; token: string | null; user: MarkieUser }>(
      "/api/auth/email-otp/verify-email",
      { method: "POST", body: JSON.stringify({ email, otp }) }
    ),

  // Forgotten passwords are recovered with a code, not a reset link. A link
  // has to land somewhere, and the only somewhere a desktop app owns is a
  // hosted web page plus a second deep-link hop back into the app. The OTP
  // plugin already does this in two requests without leaving Markie.
  requestPasswordReset: (email: string) =>
    api<{ success: boolean }>("/api/auth/forget-password/email-otp", {
      method: "POST",
      body: JSON.stringify({ email }),
    }),

  resetPassword: (email: string, otp: string, password: string) =>
    api<{ success: boolean }>("/api/auth/email-otp/reset-password", {
      method: "POST",
      body: JSON.stringify({ email, otp, password }),
    }),

  signOut: async () => {
    const asked = { token: getToken(), serverURL: getServerURL() };
    const request = api<{ success: boolean }>("/api/auth/sign-out", {
      method: "POST",
      body: "{}",
    });
    if (usesPrivateCredential()) setToken(null);
    const res = await request;
    if (getServerURL() === asked.serverURL && (getToken() === asked.token || usesPrivateCredential() && getToken() === null)) setToken(null);
    return res;
  },

  // Desktop Google or Apple sign-in. The whole flow must run in the browser
  // so better-auth's OAuth state cookie is present on the callback, so we just
  // open a server route that starts the flow and redirects to the provider.
  // After consent, the server's desktop bridge deep-links the session back in.
  //
  // The `state` nonce rides along so the deep link that comes back can prove it
  // belongs to this sign-in. Returns null when we can't mint one, which the
  // caller must surface rather than starting an unverifiable flow.
  //
  // The nonce names the server it was minted for, so the token the deep link
  // brings back is stored for, and sent to, that server only.
  googleSignInURL: (): string | null => desktopSignInURL("google"),
  // The same flow through /auth/apple-start, offered only when the server
  // says it has Apple (sign-in.tsx).
  appleSignInURL: (): string | null => desktopSignInURL("apple"),
};

function desktopSignInURL(provider: "google" | "apple"): string | null {
  const origin = getServerURL();
  const state = createAuthState({ origin });
  if (!state) return null;
  return `${origin}/auth/${provider}-start?state=${encodeURIComponent(state)}`;
}

export interface ShareMember {
  // null for a pending invite (the email hasn't joined yet)
  user_id: string | null;
  role: "viewer" | "editor";
  created_at: string;
  email: string;
  name: string | null;
  // true when this is an invited-but-not-yet-joined email
  pending?: boolean;
  // Owner's view only: true when this person has an account but has not
  // accepted the owner yet, so the document is a request in their Markie,
  // not a document (server/src/share-people-store.ts).
  waiting?: boolean;
}

export interface ShareAccess {
  role: "owner" | "editor" | "viewer";
  canRead: boolean;
  canEdit: boolean;
  canManage: boolean;
}

// Someone this account has shared with or been shared with before.
export interface ShareContact {
  email: string;
  name: string | null;
}

// A doc I own that I've shared with people (the "shared by me" tab).
export interface SharedByMeDoc {
  id: string;
  name: string;
  updated_at: string;
  memberCount: number;
  pendingCount: number;
}

// The calls a share dialog makes, against whichever server `request` talks
// to. Sharing a document goes to the server the document lives on: the
// primary server here, any other through src/lib/server-sessions.ts.
export type ApiRequest = <T>(path: string, init?: RequestInit) => Promise<{ ok: boolean; status: number; data: T | null }>;

/**
 * A Live Doc's address, as the server hands it out (server/src/live-docs.ts).
 * A Live Doc is never public, so there is only the one address, which opens
 * after a Markie sign-in for the owner and the people it is shared with.
 */
export interface LiveDocAddress {
  url: string;
  access: "private" | "shared";
  /**
   * The https origins the page's `:fetch` reaches: empty when it reaches
   * nothing, null when the server could not tell right now (a busy or failed
   * compile), which callers must treat as "may reach something".
   */
  network: string[] | null;
}

/** An https address, or http on a loopback name for local development; else null. */
function liveDocUrl(value: unknown): string | null {
  if (typeof value !== "string") return null;
  try {
    const parsed = new URL(value);
    return parsed.protocol === "https:" || (parsed.protocol === "http:" && /(^|\.)localhost$/.test(parsed.hostname)) ? parsed.href : null;
  } catch {
    return null;
  }
}

export function makeSharesClient(request: ApiRequest) {
  // Whether this server has shown it issues collab tickets. Once it has, a
  // later 404 is never read as "this server is too old", so one odd answer
  // cannot talk the app into putting the session token back on the socket.
  let issuesTickets = false;
  return {
    access: async (docId: string): Promise<ShareAccess | null> => {
      const res = await request<{ access: ShareAccess }>(
        `/api/docs/${encodeURIComponent(docId)}/access`
      );
      return res.ok ? res.data?.access ?? null : null;
    },

    // Owned docs that have at least one collaborator or pending invite.
    // null means the request failed. An empty array would read as "you have
    // shared nothing", which is a different and much more alarming statement to
    // make to someone whose network just blipped.
    sharedByMe: async (): Promise<SharedByMeDoc[] | null> => {
      const res = await request<{ docs: SharedByMeDoc[] }>("/api/docs/shared-by-me");
      return res.ok ? res.data?.docs ?? [] : null;
    },

    // People to suggest in the share dialog's "Add people" field: everyone
    // this account has shared with, plus owners who shared with it. A failed
    // request is an empty list: suggestions are a convenience, never a gate.
    contacts: async (): Promise<ShareContact[]> => {
      const res = await request<{ contacts: ShareContact[] }>("/api/docs/share-contacts");
      return res.ok ? res.data?.contacts ?? [] : [];
    },

    list: async (docId: string): Promise<ShareMember[] | null> => {
      const res = await request<{ shares: ShareMember[] }>(
        `/api/docs/${encodeURIComponent(docId)}/shares`
      );
      return res.ok ? res.data?.shares ?? [] : null;
    },

    add: async (
      docId: string,
      email: string,
      role: "viewer" | "editor"
    ): Promise<{ ok: boolean; status?: "member" | "invited" | "requested"; error?: string }> => {
      const res = await request<{ ok?: boolean; status?: "member" | "invited" | "requested"; error?: string }>(
        `/api/docs/${encodeURIComponent(docId)}/shares`,
        { method: "POST", body: JSON.stringify({ email, role }) }
      );
      if (res.ok) return { ok: true, status: res.data?.status };
      return { ok: false, error: res.data?.error ?? "Couldn't share the doc" };
    },

    // idOrEmail: a user id (member) or an email (pending invite). When the
    // document has a public link, the server swaps its token so the removed
    // person's copy stops working, and answers with the new URL. A server that
    // predates that answers without one, which reads as no change.
    remove: async (
      docId: string,
      idOrEmail: string
    ): Promise<{ ok: boolean; rotatedPublicUrl: string | null }> => {
      const res = await request<{ ok?: boolean; publicLinkRotated?: boolean; url?: string }>(
        `/api/docs/${encodeURIComponent(docId)}/shares/${encodeURIComponent(idOrEmail)}`,
        { method: "DELETE" }
      );
      const rotated = res.ok && res.data?.publicLinkRotated === true && typeof res.data.url === "string";
      return { ok: res.ok, rotatedPublicUrl: rotated ? res.data!.url! : null };
    },

    // Owner only. Anyone else gets a 403 and no URL, which reads as null here:
    // the share dialog does not ask unless the caller can manage the document.
    getPublicLink: async (docId: string): Promise<string | null> => {
      const res = await request<{ url: string | null }>(
        `/api/docs/${encodeURIComponent(docId)}/public-link`
      );
      return res.ok ? res.data?.url ?? null : null;
    },

    createPublicLink: async (docId: string): Promise<string | null> => {
      const res = await request<{ url?: string }>(
        `/api/docs/${encodeURIComponent(docId)}/public-link`,
        { method: "POST", body: "{}" }
      );
      return res.ok ? res.data?.url ?? null : null;
    },

    revokePublicLink: async (docId: string): Promise<boolean> => {
      const res = await request<{ ok?: boolean }>(
        `/api/docs/${encodeURIComponent(docId)}/public-link`,
        { method: "DELETE" }
      );
      return res.ok;
    },

    // A cloud .wd's hosted Live Doc address (server/src/live-docs.ts), for
    // everyone it opens for: the owner and its members. null when the server has no Live Docs, the document is not a Live
    // Doc, or the caller cannot open it: the server answers all three with a
    // 404 and the Library says it has no address. Anything that is not a web
    // address is no address.
    liveDocAddress: async (docId: string): Promise<LiveDocAddress | null> => {
      const res = await request<{ url?: unknown; access?: unknown; network?: unknown }>(`/api/docs/${encodeURIComponent(docId)}/live-doc`);
      if (!res.ok || !res.data) return null;
      const url = liveDocUrl(res.data.url);
      if (!url) return null;
      const access = res.data.access === "shared" ? "shared" : "private";
      // Shown to the person, so only exact https origins.
      // A server from before H3 sends no list and hosts no :fetch, so a
      // missing list is an empty one; an explicit null is "not known".
      const raw = res.data.network;
      const network = raw === null ? null
        : Array.isArray(raw) ? raw.filter((origin): origin is string => typeof origin === "string" && /^https:\/\/[a-z0-9.-]{1,253}(?::\d{1,5})?$/.test(origin)).slice(0, 50)
        : [];
      return { url, access, network };
    },

    // A pass for the live-editing socket, so the session token stays out of
    // its URL and out of the proxy logs that keep URLs. The route refuses
    // with `{ error: "no_ticket" }` (server/src/collab-tickets.ts), so a 404
    // or 405 without that code means there is no such route: a server from
    // before tickets, and the one case where the socket may still take the
    // token. That holds for Markie Cloud too, so a desktop release that lands
    // ahead of the server deploy keeps working; once Cloud runs this route it
    // never answers that way.
    collabTicket: async (docId: string): Promise<CollabTicketAnswer> => {
      const res = await request<{ ticket?: unknown; expiresAt?: unknown; error?: unknown }>(
        `/api/docs/${encodeURIComponent(docId)}/collab-ticket`,
        // The newest room this build can represent: the server keeps it out
        // of rooms that need more (server/src/collab-schema.ts).
        { method: "POST", body: JSON.stringify({ schema: COLLAB_SCHEMA_VERSION }) }
      );
      const ticket = res.ok && typeof res.data?.ticket === "string" ? res.data.ticket : "";
      if (ticket) {
        issuesTickets = true;
        const expiresAt = typeof res.data?.expiresAt === "number" ? res.data.expiresAt : 0;
        return { kind: "ticket", ticket, expiresAt };
      }
      const refusedByRoute = res.data?.error === "no_ticket";
      if (refusedByRoute || res.status === 429) issuesTickets = true;
      const noRoute = (res.status === 404 || res.status === 405) && !refusedByRoute;
      return noRoute && !issuesTickets ? { kind: "legacy" } : { kind: "failed", status: res.status };
    },
  };
}

export type SharesClient = ReturnType<typeof makeSharesClient>;

// ── people: the recipient's side of sharing (server/src/share-people.ts) ──

/** Someone wants to share a document with this account and has not been accepted yet. */
export interface ShareRequest {
  docId: string;
  name: string;
  kind: "doc" | "file";
  role: "viewer" | "editor";
  createdAt: string;
  sender: { id: string; name: string | null; email: string };
}

/** A person whose shares land (accepted) or are hidden (blocked). */
export interface SharePerson {
  id: string;
  name: string | null;
  email: string;
  since: string;
}

export function makePeopleClient(request: ApiRequest) {
  const post = (path: string) => request<{ ok?: boolean }>(path, { method: "POST", body: "{}" });
  return {
    // null when the request failed, so a blip never reads as "no requests".
    // The server lists the newest few; `count` is how many wait in all.
    requests: async (docId?: string): Promise<{ requests: ShareRequest[]; count: number } | null> => {
      const query = docId === undefined ? "" : `?docId=${encodeURIComponent(docId)}`;
      const res = await request<{ requests: ShareRequest[]; count?: number }>("/api/people/requests" + query);
      if (!res.ok) return null;
      const requests = res.data?.requests ?? [];
      return { requests, count: typeof res.data?.count === "number" ? res.data.count : requests.length };
    },
    people: async (): Promise<{ accepted: SharePerson[]; blocked: SharePerson[] } | null> => {
      const res = await request<{ accepted: SharePerson[]; blocked: SharePerson[] }>("/api/people");
      return res.ok && res.data ? { accepted: res.data.accepted ?? [], blocked: res.data.blocked ?? [] } : null;
    },
    accept: async (senderId: string) => (await post(`/api/people/${encodeURIComponent(senderId)}/accept`)).ok,
    decline: async (docId: string) => (await post(`/api/people/requests/${encodeURIComponent(docId)}/decline`)).ok,
    block: async (senderId: string) => (await post(`/api/people/${encodeURIComponent(senderId)}/block`)).ok,
    unblock: async (senderId: string) => (await post(`/api/people/${encodeURIComponent(senderId)}/unblock`)).ok,
    remove: async (senderId: string) =>
      (await request<{ ok?: boolean }>(`/api/people/${encodeURIComponent(senderId)}`, { method: "DELETE" })).ok,
  };
}

export type PeopleClient = ReturnType<typeof makePeopleClient>;

export const sharesClient: SharesClient = makeSharesClient(api);

export const peopleClient: PeopleClient = makePeopleClient(api);

const SYNC_KEY = "markie.sync.v1";

export function getSyncEnabled(): boolean {
  try {
    return localStorage.getItem(SYNC_KEY) === "true";
  } catch {
    return false;
  }
}

export function setSyncEnabled(enabled: boolean): void {
  try {
    localStorage.setItem(SYNC_KEY, String(enabled));
  } catch {
    // storage unavailable
  }
}
