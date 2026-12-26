// Signing in on the web, to read a document at /d/<id> in a browser.
//
// A private link (/d/<id> on this server) opens only for a signed-in member,
// and until now there was no way to sign in from a browser: the access page
// could only say "open your invite email". This adds the smallest web sign-in
// that does the job, on this server's own origin so the session cookie is
// there when the browser comes back to /d/<id>:
//
//   GET /auth/web-signin?next=/d/<id>   the page: Google, Apple, or an emailed code
//   GET /auth/web-google?next=/d/<id>   starts Google with the callback on next
//   GET /auth/web-apple?next=/d/<id>    starts Apple the same way, when configured
//
// With linked sign-ins, use the same verified mailbox challenge as the
// desktop. On a same-origin web sign-in, the server also sets the session
// cookie. Without identities, keep better-auth's original OTP routes.
//
// `next` is only ever a /d/<id> path, a web app page (/app, /app/new,
// /app/d/<id>) on this origin, or the pass route a hosted Live Doc sends a
// signed-out visitor to (live-docs.ts). Anything else becomes "/",
// so neither route can be used to bounce a browser somewhere else.
import { Hono, type Context } from "hono";
import { auth } from "./auth.ts";
import { reportRouteFault } from "./little-friend.ts";
import { PROVIDER_EMAIL_UNVERIFIED } from "./signup.ts";
import { BRAND_HEAD, brandLogoSvg } from "./brand.ts";

const NEXT = /^(?:\/d\/[A-Za-z0-9_-]{1,128}|\/live-docs\/pass\/[a-z2-7]{16}(?:\?state=[a-f0-9]{64})?)$/;
// The web app's pages (web-app.ts): its library, the new-document chooser,
// and one document. A signed-out visit to any of them comes back here.
const APP_NEXT = /^\/app(?:\/|\/new|\/d\/[A-Za-z0-9_-]{1,128})?$/;

export function safeNext(value: string | null | undefined): string {
  return typeof value === "string" && (NEXT.test(value) || APP_NEXT.test(value)) ? value : "/";
}

/**
 * `switchAccount` is for a browser that is already signed in as someone the
 * document was not shared with. Without it the sign-in page sends a signed-in
 * browser straight on to the document, which would put that reader back on
 * the refusal they just came from.
 */
export function webSignInHref(authBase: string, docId: string, { switchAccount = false }: { switchAccount?: boolean } = {}): string | null {
  return webSignInHrefFor(authBase, `/d/${docId}`, { switchAccount });
}

/** The same sign-in for any path `safeNext` accepts, or null for one it would not. */
export function webSignInHrefFor(authBase: string, next: string, { switchAccount = false }: { switchAccount?: boolean } = {}): string | null {
  if (!NEXT.test(next)) return null;
  return `${authBase}/auth/web-signin?next=${encodeURIComponent(next)}${switchAccount ? "&switch=1" : ""}`;
}

const esc = (s: string) =>
  s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;").replace(/'/g, "&#39;");

const PAGE_STYLE = `<style>
    :root { color-scheme: light dark; --bg:#F6F4EF; --fg:#2C2C2C; --muted:#6f665d; --line:#e7ded0; --logo-ink:#2C2C2C; --accent:#2C2C2C; --accent-text:#fff; --field:#fff; }
    @media (prefers-color-scheme: dark) { :root { --bg:#171719; --fg:#e4e4e7; --muted:#a1a1aa; --line:#2e2e33; --logo-ink:#fff; --accent:#fff; --accent-text:#171719; --field:#1f1f22; } }
    * { box-sizing: border-box; }
    body { margin:0; min-height:100vh; display:grid; place-items:center; background:var(--bg); color:var(--fg);
      font:16px/1.5 system-ui,-apple-system,"Segoe UI",sans-serif; padding:24px; }
    main { width:100%; max-width:340px; text-align:center; }
    .m { color:var(--logo-ink); line-height:0; margin-bottom:8px; }
    h1 { font-size:20px; margin:4px 0 6px; }
    p { color:var(--muted); font-size:14px; margin:0 0 18px; }
    p strong { color:var(--fg); overflow-wrap:anywhere; }
    a.btn, button { display:block; width:100%; padding:11px 14px; border-radius:10px; font:600 15px system-ui,sans-serif;
      border:1px solid var(--line); background:var(--field); color:var(--fg); text-decoration:none; cursor:pointer; }
    a.btn.primary, button.primary { background:var(--accent); color:var(--accent-text); border-color:var(--accent); }
    a.btn.second { margin-top:10px; }
    input { width:100%; padding:11px 12px; border-radius:10px; border:1px solid var(--line); background:var(--field); color:var(--fg); font-size:16px; margin-bottom:10px; }
    .or { margin:16px 0; font-size:12px; color:var(--muted); }
    .err { color:#dc2626; font-size:13px; min-height:18px; margin-top:10px; }
    [hidden] { display:none !important; }
  </style>`;

/** A run of text, with `{ strong }` for the address a reader has to recognise. */
export type NoticeText = Array<string | { strong: string }>;

/**
 * The small page a /d/ link shows instead of a document: a heading, a few
 * lines, and one way forward. Every piece is escaped here, so callers pass
 * plain text, including names and addresses someone else typed.
 */
export function renderSignInNotice({ title, heading, lines, action }: {
  title: string;
  heading: string;
  lines: NoticeText[];
  action: { href: string; label: string } | null;
}): string {
  const text = (parts: NoticeText) => parts.map((p) => (typeof p === "string" ? esc(p) : `<strong>${esc(p.strong)}</strong>`)).join("");
  return `<!doctype html>
<html lang="en"><head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="robots" content="noindex">
  <meta name="referrer" content="no-referrer">
  <title>${esc(title)} · Markie</title>
  ${BRAND_HEAD}
  ${PAGE_STYLE}
</head><body>
  <main>
    <div class="m">${brandLogoSvg(160)}</div>
    <h1>${esc(heading)}</h1>
    ${lines.map((line) => `<p>${text(line)}</p>`).join("\n    ")}
    ${action ? `<a class="btn primary" href="${esc(action.href)}">${esc(action.label)}</a>` : ""}
  </main>
</body></html>`;
}

// The same refusal the desktop bridge explains (index.ts): with linked
// sign-ins on, Google or Apple never joins an existing account just because
// the addresses match. Linking happens in the desktop app.
const NOT_LINKED = "This email already has a Markie account. Sign in with an email code, then link this sign-in in the Markie app under Settings, Account, Manage linked sign-ins.";
// A new account needs an address the provider verified (signup.ts).
const UNVERIFIED = "That Google or Apple account's email isn't verified. Verify it with the provider, or sign in with an email code.";

export function renderWebSignInPage({ next, google, apple = false, failed, notLinked = false, unverified = false, linkedEmails = false }: {
  next: string; google: boolean; apple?: boolean; failed: boolean; notLinked?: boolean; unverified?: boolean; linkedEmails?: boolean;
}): string {
  const googleHref = `/auth/web-google?next=${encodeURIComponent(next)}`;
  const appleHref = `/auth/web-apple?next=${encodeURIComponent(next)}`;
  const provider = google || apple;
  const sendPath = linkedEmails ? "/api/account/identities/sign-in/start" : "/api/auth/email-otp/send-verification-otp";
  const verifyPath = linkedEmails ? "/api/account/identities/sign-in/verify" : "/api/auth/sign-in/email-otp";
  return `<!doctype html>
<html lang="en"><head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="robots" content="noindex">
  <title>Sign in · Markie</title>
  ${BRAND_HEAD}
  ${PAGE_STYLE}
</head><body>
  <main>
    <div class="m">${brandLogoSvg(160)}</div>
    <h1>Sign in to Markie</h1>
    <p>${next.startsWith("/app") ? "Sign in to open your documents." : "Use the account this document belongs to."}${linkedEmails ? " Any verified email linked to that account works." : ""}</p>
    ${[
      google ? `<a class="btn primary" href="${esc(googleHref)}">Continue with Google</a>` : "",
      apple ? `<a class="btn${google ? " second" : " primary"}" href="${esc(appleHref)}">Continue with Apple</a>` : "",
      provider ? `<div class="or">or get a code by email</div>` : "",
    ].join("")}
    <form id="send">
      <input id="email" type="email" autocomplete="email" placeholder="you@example.com" required aria-label="Email">
      <button type="submit"${provider ? "" : ' class="primary"'}>Email me a code</button>
    </form>
    <form id="verify" hidden>
      <p id="sent"></p>
      <input id="code" inputmode="numeric" autocomplete="one-time-code" maxlength="6" placeholder="6-digit code" required aria-label="Code">
      <button type="submit" class="primary">Sign in</button>
    </form>
    <div class="err" id="err" role="alert">${notLinked ? esc(NOT_LINKED) : unverified ? esc(UNVERIFIED) : failed ? "Sign-in didn't complete. Try again." : ""}</div>
  </main>
  <script>
    (function () {
      var next = ${JSON.stringify(next)};
      var linked = ${JSON.stringify(linkedEmails)}, address, challenge;
      var send = document.getElementById("send"), verify = document.getElementById("verify");
      var err = document.getElementById("err"), email = document.getElementById("email"), code = document.getElementById("code");
      function post(path, body) {
        return fetch(path, { method: "POST", credentials: "same-origin", redirect: "error", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
      }
      send.addEventListener("submit", async function (e) {
        e.preventDefault(); err.textContent = "";
        if (email.disabled) return;
        email.disabled = true;
        address = email.value.trim();
        try {
          var r = await post("${sendPath}", linked ? { email: address } : { email: address, type: "sign-in" });
          if (!r.ok) { err.textContent = r.status === 429 ? "Too many tries. Wait a minute." : "Couldn't send a code to that address."; return; }
          if (linked) {
            challenge = await r.json();
            if (!challenge || !challenge.challengeId || !challenge.flowId) throw Error();
          }
          document.getElementById("sent").textContent = "We sent a code to " + address + ".";
          send.hidden = true; verify.hidden = false; code.focus();
        } catch { err.textContent = "Couldn't reach Markie."; }
        finally { email.disabled = false; }
      });
      verify.addEventListener("submit", async function (e) {
        e.preventDefault(); err.textContent = "";
        if (code.disabled || !address || (linked && !challenge)) return;
        code.disabled = true;
        try {
          var r = await post("${verifyPath}", linked
            ? { challengeId: challenge.challengeId, flowId: challenge.flowId, code: code.value.trim() }
            : { email: address, otp: code.value.trim() });
          if (r.ok) { location.replace(next); return; }
          err.textContent = r.status === 403
            ? "Sign-in isn't available for this address."
            : r.status === 429
              ? "Too many tries. Wait a minute, then try the code again."
              : "That code isn't right, or it expired.";
        } catch { err.textContent = "Couldn't reach Markie."; }
        finally { code.disabled = false; }
      });
    })();
  </script>
</body></html>`;
}

/**
 * Always served on this server's own origin. A web app page in `next` is
 * reached on this origin first and sent on to the docs host from there
 * (index.ts), so Google's or Apple's callback and the emailed code all set
 * the session cookie here, where the app asks for it.
 */
export function createWebSignIn({ authBase, google, apple = false, linkedEmails = false }: { authBase: string; google: boolean; apple?: boolean; linkedEmails?: boolean }) {
  const app = new Hono();
  app.get("/auth/web-signin", async (c) => {
    c.header("Cache-Control", "private, no-store");
    c.header("Referrer-Policy", "no-referrer");
    const next = safeNext(c.req.query("next"));
    const failed = c.req.query("error") !== undefined;
    // better-auth adds its own error after the "error=1" this page put on the
    // way out, so the reason is any of them, not the first.
    const errors = c.req.queries("error") ?? [];
    const notLinked = errors.includes("account_not_linked"), unverified = errors.includes(PROVIDER_EMAIL_UNVERIFIED);
    // An emailed link lands on the website's origin, which never carries this
    // server's session cookie, so /d/ sends every such reader here. One who is
    // already signed in on this origin goes straight back to the document
    // rather than typing a fresh code on every click. Only a /d/ path is ever
    // a target, and that page decides access again from the session itself.
    if (next !== "/" && !failed && c.req.query("switch") === undefined) {
      const session = await auth.api.getSession({ headers: c.req.raw.headers }).catch(() => null);
      if (session?.user?.id) return c.redirect(next, 302);
    }
    return c.html(renderWebSignInPage({ next, google, apple, failed, notLinked, unverified, linkedEmails }));
  });
  const start = (provider: "google" | "apple", label: string) => async (c: Context) => {
    const next = safeNext(c.req.query("next"));
    try {
      const res = await auth.api.signInSocial({
        body: {
          provider,
          callbackURL: `${authBase}${next}`,
          errorCallbackURL: `${authBase}/auth/web-signin?next=${encodeURIComponent(next)}&error=1`,
        },
        asResponse: true,
      });
      const { url } = (await res.clone().json()) as { url?: string };
      if (!url) return c.text(`Could not start ${label} sign-in.`, 500);
      const headers = new Headers({ location: url, "cache-control": "no-store" });
      for (const ck of res.headers.getSetCookie()) headers.append("set-cookie", ck);
      return new Response(null, { status: 302, headers });
    } catch (err) {
      console.error(`web-${provider} error:`, err);
      reportRouteFault(err, c);
      return c.text(`Could not start ${label} sign-in.`, 500);
    }
  };
  const startGoogle = start("google", "Google");
  app.get("/auth/web-google", (c) => (google ? startGoogle(c) : c.redirect("/auth/web-signin", 302)));
  // Without Apple configured there is no route, as with /auth/apple-start.
  if (apple) app.get("/auth/web-apple", start("apple", "Apple"));
  return app;
}
