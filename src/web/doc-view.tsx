// The read view: how a document shared on the web opens, at /d/<id> for its
// members and /s/<token> for anyone with its public link. The hosted page's
// look (brand left, the title, the actions right, one centred column) with
// what a reader reaches for: the section rail, pictures that enlarge, Copy
// all, Export, and Edit for an account that may edit. The editor is one
// click away, in place; this is always where a link lands.
//
// The server serves this as the web app's shell and holds nothing about the
// document in it (server/src/doc-view.ts, public.ts). What the page reads, it
// reads from the API origin itself: a member's document with the browser's
// own session, exactly what that account may read, and a public link's text
// from /s/<token>/raw with no session at all, as the phone does. A browser
// that is not signed in sees the sign-in, never the document.
import "./doc-view.css";
import "@/components/documents/document-workspace.css";
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { getAuthToken, peopleClient, type ShareRequest } from "@/lib/auth-client";
import { compileDarkmownPreview } from "@/lib/darkmown/preview";
import { darkmownFrameSandbox, projectDarkmownTheme } from "@/lib/darkmown/frame";
import { exportRichDocument, type RichDocument } from "@/lib/office/rich-document";
import { applyTheme, THEME_APPLIED_EVENT } from "@/lib/theme";
import { applyColorMode, COLOR_MODE_CHANGED_EVENT, getColorMode } from "@/lib/color-mode";
import { pinnedLookFrom, pinnedLookTokens, pinnedLookType, type PinnedLook } from "@/lib/pinned-look";
import type { ThemeTokens } from "@/lib/theme";
import { MarkdownStyleScope } from "@/components/markdown-style-scope";
import { MarkieLogo } from "@/components/markie-logo";
import { CopyAllButton } from "@/components/copy-all-button";
import { CsvTable } from "@/components/csv-table/csv-table";
import { isCsvName } from "@/lib/csv-table";
import { ImageLightbox } from "@/components/image-lightbox";
import { HtmlSectionRail } from "@/components/section-rail";
import { HideBarButton, ShowBarButton } from "./bar-controls";
import { useBarVisibility } from "./bar-visibility";
import { loadDocLinks, loadDocLook, SessionEndedError, type EditorKind } from "./cloud";
import { pinnedTypeVars } from "./view-theme";
import { viewSignInHref, type ViewRoute } from "./routes";
import { checkReaderSession, readerSessionChannel, type WebSessionUser } from "./session";
import { memberAssetUrl, parseViewLinks, publicAssetUrl, viewHtml, type AssetUrl, type ViewLinks } from "./view-content";
import { loadDoc } from "./web-document";
import { WebExportMenu, type WebExportSource } from "./web-export";

const WordDocumentEditor = lazy(() => import("@/components/documents/word-document-editor").then((m) => ({ default: m.WordDocumentEditor })));

/** One document, as the read view draws it. */
export interface ViewDoc {
  name: string;
  kind: EditorKind;
  text: string;
  office: RichDocument | null;
  originalBytes?: Uint8Array;
  /** The id the editor opens, when this account may edit. */
  editId: string | null;
  assetUrl: AssetUrl | null;
  /** Where its links to other documents lead for this reader; null mutes them all. */
  links: ViewLinks | null;
  /** The look its owner pinned to it, checked; null draws the hosted page's own. Markdown only. */
  look: PinnedLook | null;
}

type ViewState =
  | { state: "loading" }
  | { state: "signed-out" }
  | { state: "no-access" }
  | { state: "pending"; sender: ShareRequest["sender"] }
  | { state: "gone" }
  | { state: "error"; message: string }
  | { state: "ready"; doc: ViewDoc };

/** The name and format the server put on a public link's page (server/src/web-app.ts withDocMeta). */
export function publicDocMeta(doc: Pick<Document, "querySelector">): { name: string; format: string } {
  const read = (key: string) => doc.querySelector(`meta[name="${key}"]`)?.getAttribute("content") ?? "";
  return { name: read("markie-doc-name") || "Shared document", format: read("markie-doc-format") || "markdown" };
}

export function publicKind(format: string): EditorKind {
  return format === "darkmown" ? "darkmown" : format === "text" ? "text" : "markdown";
}

async function loadMember(id: string, apiOrigin: string, user: WebSessionUser | null): Promise<ViewState> {
  if (!user) return { state: "signed-out" };
  try {
    const doc = await loadDoc(id);
    if (!doc) {
      // Only this recipient's own requests may identify the sender. An
      // unknown ID and a document shared with someone else still look alike.
      const list = await peopleClient.requests(id);
      if (!list) return { state: "error", message: "Couldn't check your sharing requests. Try again." };
      const pending = list.requests.find((r) => r.docId === id);
      return pending ? { state: "pending", sender: pending.sender } : { state: "no-access" };
    }
    // The first read can claim an invitation. Links and the pinned look
    // must see that grant, not race it and silently disappear until reload.
    const [links, look] = doc.store === "docs" && doc.kind === "markdown"
      ? await Promise.all([loadDocLinks(id), loadDocLook(id)]) : [null, null];
    // A Word, RTF or ODT file Markie keeps read-only to protect what it can't
    // edit (a table in an RTF, say) opens read-only in the editor too, so it
    // is not offered for editing here.
    const editable = doc.role !== "viewer" && doc.kind !== "unsupported" && doc.office?.canEdit !== false;
    return {
      state: "ready",
      doc: {
        name: doc.name, kind: doc.kind, text: doc.text, office: doc.office, originalBytes: doc.originalBytes,
        editId: editable ? doc.id : null,
        // Only the text store has per-document assets (server/src/assets.ts)
        // and links to other documents (server/src/doc-links.ts).
        assetUrl: doc.store === "docs" ? memberAssetUrl(apiOrigin, id) : null,
        links, look,
      },
    };
  } catch (error) {
    if (error instanceof SessionEndedError) return { state: "signed-out" };
    return { state: "error", message: error instanceof Error ? error.message : "Couldn't open this document." };
  }
}

async function loadPublic(token: string, apiOrigin: string, user: WebSessionUser | null, fetcher: typeof fetch = fetch): Promise<ViewState> {
  const { name, format } = publicDocMeta(document);
  // A Live Doc is never public, and the server serves none from a public
  // link. A page that still names one shows the same "gone" as a dead link.
  if (format === "darkmown") return { state: "gone" };
  let response: Response;
  try {
    // No credentials: the link alone is what reads a public document.
    response = await fetcher(`${apiOrigin}/s/${encodeURIComponent(token)}/raw`, { cache: "no-store", credentials: "omit" });
  } catch {
    return { state: "error", message: "Can't reach Markie. Check your connection and reload." };
  }
  if (response.status === 404) return { state: "gone" };
  if (!response.ok) return { state: "error", message: "Markie couldn't load this document. Reload to try again." };
  const text = await response.text();
  // Edit is offered to an account that may edit the document behind the
  // link, and the server names its id to that account only.
  let editId: string | null = null;
  const bearer = user ? getAuthToken() : null;
  if (bearer) {
    try {
      const res = await fetcher(`${apiOrigin}/api/public-links/${encodeURIComponent(token)}/editor`, { cache: "no-store", headers: { Authorization: `Bearer ${bearer}` } });
      const data = res.ok ? ((await res.json()) as { docId?: unknown }) : null;
      if (typeof data?.docId === "string" && /^[A-Za-z0-9_-]{1,128}$/.test(data.docId)) editId = data.docId;
    } catch {
      // Reading never depends on it.
    }
  }
  const kind = publicKind(format);
  const [links, look] = kind === "markdown"
    ? await Promise.all([loadPublicLinks(token, apiOrigin, fetcher), loadPublicLook(token, apiOrigin, fetcher)])
    : [null, null];
  return { state: "ready", doc: { name, kind, text, office: null, editId, assetUrl: publicAssetUrl(apiOrigin, token), links, look } };
}

/**
 * The look pinned to a public page's document (server/src/public.ts GET
 * /s/:token/theme), read with the link alone and checked again here. Null
 * when nothing is pinned or the server could not say.
 */
export async function loadPublicLook(token: string, apiOrigin: string, fetcher: typeof fetch = fetch): Promise<PinnedLook | null> {
  try {
    const res = await fetcher(`${apiOrigin}/s/${encodeURIComponent(token)}/theme`, { cache: "no-store", credentials: "omit" });
    return res.ok ? pinnedLookFrom(await res.json()) : null;
  } catch {
    return null;
  }
}

/**
 * Paints a pinned look's colours and faces on the page while its document is
 * open, the way the desktop does for a member, and puts the reader's own
 * back afterwards. A change of colour mode repaints the reader's theme, so
 * the pinned one is painted again after it.
 */
function usePinnedTokens(tokens: ThemeTokens | null): void {
  useEffect(() => {
    if (!tokens) return;
    const paint = () => applyTheme(tokens);
    paint();
    window.addEventListener(COLOR_MODE_CHANGED_EVENT, paint);
    return () => {
      window.removeEventListener(COLOR_MODE_CHANGED_EVENT, paint);
      applyColorMode(getColorMode());
    };
  }, [tokens]);
}

/**
 * Where a public page's links lead (server/src/public.ts GET /s/:token/links):
 * another public page of the same owner, or muted. Read with the link alone,
 * like the text. Null when the server could not say.
 */
async function loadPublicLinks(token: string, apiOrigin: string, fetcher: typeof fetch): Promise<ViewLinks | null> {
  try {
    const res = await fetcher(`${apiOrigin}/s/${encodeURIComponent(token)}/links`, { cache: "no-store", credentials: "omit" });
    if (!res.ok) return null;
    return parseViewLinks(await res.json(), () => "");
  } catch {
    return null;
  }
}

/** A CSV or TSV, which the view draws as a table rather than as text. */
export function isCsvView(doc: Pick<ViewDoc, "name" | "kind">): boolean {
  return (doc.kind === "text" || doc.kind === "markdown") && isCsvName(doc.name);
}

/** The tab's title for each state that has no document to name, matching what the page says. */
export const VIEW_TITLES: Record<ViewState["state"], string> = {
  loading: "Opening document",
  "signed-out": "Sign in to read this",
  "no-access": "Can't open this document",
  pending: "Share request",
  gone: "Link no longer available",
  error: "Couldn't open this document",
  ready: "Document",
};

function exportSource(kind: EditorKind): WebExportSource {
  return kind === "darkmown" ? "darkmown" : kind === "office" ? "office" : kind === "text" ? "text" : "markdown";
}

/** The page's tone, as the app's colour mode painted it. */
function usePageTone(): "light" | "dark" {
  const read = () => (document.documentElement.dataset.themeTone === "dark" ? "dark" : "light");
  const [tone, setTone] = useState<"light" | "dark">(read);
  useEffect(() => {
    const update = () => setTone(read());
    window.addEventListener(THEME_APPLIED_EVENT, update);
    const observer = new MutationObserver(update);
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme-tone"] });
    return () => { window.removeEventListener(THEME_APPLIED_EVENT, update); observer.disconnect(); };
  }, []);
  return tone;
}

export interface DocViewProps {
  route: ViewRoute;
  apiOrigin: string;
  user: WebSessionUser | null;
  /** Opens the editor on this id, in place. */
  onEdit: (id: string) => void;
  onSessionChange?: () => void;
}

const reloadSession = () => window.location.reload();

export function DocView({ route, apiOrigin, user, onEdit, onSessionChange = reloadSession }: DocViewProps) {
  const [view, setView] = useState<ViewState>({ state: "loading" });
  const [reload, setReload] = useState(0);
  const bar = useBarVisibility("view");
  const routeKey = route.kind === "member" ? `d:${route.id}` : `s:${route.token}`;

  useEffect(() => {
    let live = true;
    setView({ state: "loading" });
    const load = route.kind === "member" ? loadMember(route.id, apiOrigin, user) : loadPublic(route.token, apiOrigin, user);
    void load.then((next) => { if (live) setView(next); });
    return () => { live = false; };
    // routeKey stands for the route.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [routeKey, apiOrigin, user, reload]);

  const doc = view.state === "ready" ? view.doc : null;
  // A pinned look is for a Markdown page; a CSV is drawn as its table.
  const look = doc && !isCsvView(doc) ? doc.look : null;
  // One path for the whole look: the owner's colours, spacing and faces as
  // one set of tokens, painted the way the desktop paints a member's window.
  const lookTokens = useMemo(() => (look ? pinnedLookTokens(look) : null), [look]);
  usePinnedTokens(lookTokens);
  // A look whose colours could not be used still gives its type to the document.
  const lookType = useMemo(() => (look && !lookTokens ? pinnedTypeVars(pinnedLookType(look)) : null), [look, lookTokens]);
  useEffect(() => {
    document.title = `${doc ? doc.name : VIEW_TITLES[view.state]} · Markie`;
  }, [doc, view.state]);

  const signIn = route.kind === "member" ? viewSignInHref(route.id, apiOrigin) : null;
  const html = useMemo(() => (doc && !isCsvView(doc) && (doc.kind === "markdown" || doc.kind === "text") ? viewHtml(doc.kind, doc.text, doc.assetUrl, doc.links ?? new Map()) : null), [doc]);
  const pinnedStyle = look?.style ?? null;
  const readText = useCallback(() => doc?.text ?? "", [doc]);
  const original = useMemo(() => (doc?.office ? async () => new Uint8Array(await exportRichDocument(doc.office!)) : doc?.originalBytes ? async () => doc.originalBytes! : undefined), [doc]);

  return <div className="markie-view flex h-screen flex-col" data-web-view={route.kind} data-bar-hidden={bar.hidden ? "true" : "false"} data-view-state={view.state}
    data-pinned-look={look ? (lookTokens ? "colors" : "style") : undefined}>
    {bar.hidden ? <ShowBarButton onShow={bar.show} /> : <header className="markie-view-bar" data-web-view-bar>
      <a className="markie-view-brand" href={user ? "/app" : "/"} aria-label={user ? "Your Markie documents" : "Markie"}><MarkieLogo width={104} title={null} /></a>
      <span className="markie-view-title" data-web-view-title>{doc?.name ?? ""}</span>
      <nav className="markie-view-nav" aria-label="Document">
        {user ? <a className="markie-view-icon" href="/app">Library</a> : null}
        {doc ? <CopyAllButton text={doc.text} read={readText} /> : null}
        {doc && doc.kind !== "unsupported" ? <WebExportMenu name={doc.name} source={exportSource(doc.kind)} read={readText}
          html={html ? () => html : undefined} original={original} markdownStyle={pinnedStyle} buttonClassName="markie-view-icon" /> : null}
        {doc?.editId ? <button type="button" data-web-edit className="markie-view-btn primary" onClick={() => onEdit(doc.editId!)}>
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="M12 20h9" /><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z" /></svg>
          Edit
        </button> : null}
        {!user && signIn ? <a data-web-sign-in-to-edit className="markie-view-btn primary" href={signIn}>Sign in to edit</a> : null}
        {!user && route.kind === "public" ? <a className="markie-view-btn ghost" href="/download">Get Markie</a> : null}
        {user ? <span className="markie-view-who" title={`Signed in as ${user.email}`}><span className="sr-only">Signed in as </span>{user.email}</span> : null}
        <span className="markie-view-sep" aria-hidden="true" />
        <HideBarButton onHide={bar.hide} className="markie-view-icon" />
      </nav>
    </header>}

    {view.state === "signed-out" || view.state === "no-access" || view.state === "pending"
      ? route.kind === "member" && <BlockedMember key={routeKey} id={route.id} view={view} apiOrigin={apiOrigin} user={user} onSessionChange={onSessionChange} onRetry={() => setReload((n) => n + 1)} />
      : <ViewBody view={view} html={html} markdownStyle={pinnedStyle} type={lookType} onRetry={() => setReload((n) => n + 1)} />}
  </div>;
}

type BlockedView = Extract<ViewState, { state: "signed-out" | "no-access" | "pending" }>;

function BlockedMember({ id, view, user, apiOrigin, onSessionChange, onRetry }: {
  id: string; view: BlockedView; user: WebSessionUser | null; apiOrigin: string; onSessionChange: () => void; onRetry: () => void;
}) {
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const active = useRef(false);
  const checking = useRef(false);
  const check = useCallback(async (action: "return" | "retry" | "accept" | "session") => {
    if (checking.current || !active.current || document.hidden) return;
    const path = window.location.pathname;
    const current = () => active.current && path === window.location.pathname;
    checking.current = true;
    setBusy(true);
    setError("");
    try {
      const session = await checkReaderSession(apiOrigin, user);
      if (!current()) return;
      if (session === "changed") return onSessionChange();
      if (action === "session") return;
      if (session === "signed-out") {
        if (action === "retry") setError("No sign-in found in this browser.");
        return;
      }
      if (action === "accept" && view.state === "pending" && !await peopleClient.accept(view.sender.id)) {
        if (current()) setError("Couldn't accept this sender. Try again.");
        return;
      }
      if (current()) onRetry();
    } catch {
      if (current() && (action === "retry" || action === "accept")) setError("Can't reach Markie. Try again.");
    } finally {
      checking.current = false;
      if (current()) setBusy(false);
    }
  }, [apiOrigin, user, view, onRetry, onSessionChange]);

  useEffect(() => {
    active.current = true;
    const channel = readerSessionChannel();
    if (channel) channel.onmessage = (e) => { if (e.data === "check") void check("session"); };
    const returned = () => void check("return");
    window.addEventListener("focus", returned);
    window.addEventListener("pageshow", returned);
    document.addEventListener("visibilitychange", returned);
    return () => {
      active.current = false;
      channel?.close();
      window.removeEventListener("focus", returned);
      window.removeEventListener("pageshow", returned);
      document.removeEventListener("visibilitychange", returned);
    };
  }, [check]);

  const retry = <button type="button" className="markie-view-btn ghost" disabled={busy} onClick={() => void check("retry")}>Check again</button>;
  const problem = error && <p role="alert">{error}</p>;
  if (view.state === "signed-out") {
    // The same notice for every id, existing or not: it names nothing.
    return <main className="markie-view-notice" data-web-view-notice="signed-out">
      <h1>Sign in to read this document</h1>
      <p>Use a Markie account with access. If you signed in on another tab, check again.</p>
      {problem}
      <div className="markie-view-actions">
        <a className="markie-view-btn primary" href={viewSignInHref(id, apiOrigin)}>Sign in</a>
        {retry}
        <a className="markie-view-btn ghost" href="/download">Get Markie</a>
      </div>
    </main>;
  }
  if (view.state === "no-access") {
    // Names who is signed in, which this browser already knows, and nothing
    // about the document: the same answer for an id that does not exist.
    return <main className="markie-view-notice" data-web-view-notice="no-access">
      <h1>This account can&apos;t open this document</h1>
      <p>You&apos;re signed in as <strong>{user?.email}</strong>. Check your sharing requests or try another account with access.</p>
      {problem}
      <div className="markie-view-actions">
        <a className="markie-view-btn primary" href={viewSignInHref(id, apiOrigin, { switchAccount: true })}>Sign in with a different account</a>
        {retry}
        <a className="markie-view-btn ghost" href="/app">Your documents</a>
      </div>
    </main>;
  }
  return <main className="markie-view-notice" data-web-view-notice="pending">
    <h1>Accept this sender to read the document</h1>
    <p><strong>{view.sender.email}</strong> wants to share with <strong>{user?.email}</strong>.</p>
    <p>Accepting adds all documents from this sender to your library, including future shares.</p>
    {problem}
    <div className="markie-view-actions">
      <button type="button" className="markie-view-btn primary" disabled={busy} onClick={() => void check("accept")}>Accept sender</button>
      {retry}
      <a className="markie-view-btn ghost" href="/app">Your documents</a>
    </div>
  </main>;
}

function ViewBody({ view, html, markdownStyle, type, onRetry }: {
  view: Exclude<ViewState, BlockedView>; html: string | null; markdownStyle: unknown; type: Record<string, string> | null; onRetry: () => void;
}) {
  if (view.state === "loading") return <p role="status" className="markie-view-notice">Opening document…</p>;
  if (view.state === "gone") {
    return <main className="markie-view-notice" data-web-view-notice="gone">
      <h1>This link is no longer available</h1>
      <p>The document was unshared, or the link changed.</p>
    </main>;
  }
  if (view.state === "error") {
    return <main className="markie-view-notice" role="alert">
      <h1>Couldn&apos;t open this document</h1>
      <p>{view.message}</p>
      <div className="markie-view-actions"><button type="button" className="markie-view-btn ghost" onClick={onRetry}>Try again</button></div>
    </main>;
  }
  const { doc } = view;
  if (doc.kind === "darkmown") return <DarkmownView source={doc.text} name={doc.name} />;
  if (doc.kind === "office" && doc.office) {
    return <div className="markie-view-office docs-workspace docs-workspace-embedded w-full min-h-0 flex-1"><div className="docs-main"><div className="docs-editor-area">
      <Suspense fallback={<p role="status" className="markie-view-notice">Opening document…</p>}>
        <WordDocumentEditor document={doc.office} readOnly reading onChange={() => {}} />
      </Suspense>
    </div></div></div>;
  }
  // A CSV or TSV reads as its table, never as a column of commas. Read-only:
  // editing is the editor's, behind the Edit button.
  // (The server files a .csv under "markdown", so a public link names it that.)
  if (isCsvView(doc)) {
    return <main className="markie-view-csv" data-web-view-csv><CsvTable text={doc.text} name={doc.name} readOnly /></main>;
  }
  if (doc.kind === "unsupported" || html === null) {
    return <main className="markie-view-notice"><h1>{doc.name}</h1><p>Markie can&apos;t show this kind of file in the browser. Export it to download the original.</p></main>;
  }
  return <ReadingColumn html={html} markdownStyle={markdownStyle} type={type} codeOnly={type !== null} />;
}

/**
 * The rendered document, with the section rail beside it and pictures that
 * enlarge. `type` is a pinned look's faces and spacing as custom properties,
 * for a look whose colours could not be used (view-theme.ts).
 */
function ReadingColumn({ html, markdownStyle, type, codeOnly }: { html: string; markdownStyle: unknown; type: Record<string, string> | null; codeOnly: boolean }) {
  const [scroller, setScroller] = useState<HTMLDivElement | null>(null);
  const [article, setArticle] = useState<HTMLElement | null>(null);

  // Pictures open in the viewer on a click. A picture inside a link stays the
  // link's (collectImages), so only the others become buttons the keyboard
  // can reach: Enter or Space opens the viewer the same way.
  useEffect(() => {
    if (!article) return;
    for (const img of Array.from(article.querySelectorAll<HTMLImageElement>("img"))) {
      if (img.closest("a, [data-markie-embed]")) continue;
      img.dataset.markieZoomable = "";
      img.tabIndex = 0;
      img.setAttribute("role", "button");
      const alt = img.getAttribute("alt")?.trim();
      img.setAttribute("aria-label", alt ? `Enlarge picture: ${alt}` : "Enlarge picture");
    }
    const onKey = (event: KeyboardEvent) => {
      const target = event.target;
      if (!(target instanceof HTMLImageElement) || !("markieZoomable" in target.dataset)) return;
      if (event.key !== "Enter" && event.key !== " ") return;
      event.preventDefault();
      target.click();
    };
    article.addEventListener("keydown", onKey);
    return () => article.removeEventListener("keydown", onKey);
  }, [article, html]);

  // Math needs KaTeX's stylesheet, which is large: fetched only for a
  // document that has math in it.
  useEffect(() => {
    if (!html.includes('class="katex')) return;
    let style: HTMLStyleElement | null = null;
    let live = true;
    void import("@/lib/katex-css.generated").then(({ KATEX_CSS }) => {
      if (!live || document.querySelector("style[data-markie-katex]")) return;
      style = Object.assign(document.createElement("style"), { textContent: KATEX_CSS });
      style.dataset.markieKatex = "";
      document.head.appendChild(style);
    });
    return () => { live = false; style?.remove(); };
  }, [html]);

  return <div className="markie-view-body">
    <HtmlSectionRail root={article} scroller={scroller} content={html} />
    <div ref={setScroller} className="markie-view-scroll" data-web-view-scroll>
      {/* The scope keeps this document to the style pinned to it (or none),
          whatever style this browser's own account uses in the editor. Its
          faces come with the pinned theme, painted on the page; only when
          the theme's colours could not be used does the scope set the code
          face itself. */}
      <MarkdownStyleScope style={markdownStyle} fonts={codeOnly ? "code" : "none"} className="contents">
        <main className="markie-view-main">
          <article ref={setArticle} className="markdown-body" data-web-view-content style={type ? (type as CSSProperties) : undefined} dangerouslySetInnerHTML={{ __html: html }} />
        </main>
      </MarkdownStyleScope>
    </div>
    <ImageLightbox container={scroller} openOn="click" />
  </div>;
}

/**
 * A Darkmown document on the web, in the same sandboxed frame the web app's
 * editor uses (src/lib/darkmown/frame.ts): an opaque origin, no network, no
 * storage, no host bridge, and only the pinned interpreter may run. It opens
 * as a still preview; its controls run after the reader turns them on, for
 * exactly this text, as DESIGN.md asks of every Darkmown host.
 */
function DarkmownView({ source, name }: { source: string; name: string }) {
  const tone = usePageTone();
  const [running, setRunning] = useState(false);
  const [reset, setReset] = useState(0);
  const [result, setResult] = useState<{ key: string; srcDoc?: string; error?: string } | null>(null);
  const frame = useRef<HTMLIFrameElement>(null);
  // A running frame follows the tone by message; a still one is rebuilt in it.
  const key = `${running}:${reset}:${running ? "runtime" : tone}`;

  useEffect(() => {
    const controller = new AbortController();
    let live = true;
    void compileDarkmownPreview(source, running, { signal: controller.signal, colorScheme: tone }).then(
      (preview) => { if (live) setResult({ key, srcDoc: preview.srcDoc }); },
      (error: unknown) => { if (live) setResult({ key, error: error instanceof Error ? error.message : "Darkmown could not build this document." }); },
    );
    return () => { live = false; controller.abort(); };
    // The key covers running, reset and the still frame's tone.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [source, key]);

  useEffect(() => { if (running) projectDarkmownTheme(frame.current, tone); }, [running, tone, result]);
  const current = result?.key === key ? result : null;

  return <div className="markie-view-darkmown" data-web-view-darkmown={running ? "running" : "still"}>
    <div className="markie-view-darkmown-head">
      <strong>Interactive document</strong>
      <span>{running ? "Controls on. Local state only: no network, files or storage." : "Its controls are off until you turn them on."}</span>
      <span className="flex-1" />
      {running
        ? <><button type="button" className="markie-view-btn ghost" onClick={() => setReset((n) => n + 1)}>Reset</button>
          <button type="button" className="markie-view-btn ghost" onClick={() => setRunning(false)}>Turn off</button></>
        : <button type="button" data-web-darkmown-run className="markie-view-btn primary" onClick={() => setRunning(true)}>Turn on controls</button>}
    </div>
    {current?.error ? <p role="alert">{current.error}</p>
      : current?.srcDoc ? <iframe ref={frame} key={key} title={name} sandbox={darkmownFrameSandbox(running)} referrerPolicy="no-referrer"
        style={{ colorScheme: tone }} srcDoc={current.srcDoc} onLoad={() => { if (running) projectDarkmownTheme(frame.current, tone); }} />
      : <p role="status">Building the document…</p>}
  </div>;
}
