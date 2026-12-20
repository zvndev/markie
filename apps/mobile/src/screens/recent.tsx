// Home: the newest documents in the account, owned and shared, with the ones
// an agent made marked as such.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DocumentFormatMark } from "@/components/document-format-mark";
import { ApiError, type ApiClient } from "../lib/api";
import { docTypeGroup as filterGroup } from "../lib/docs";
import { isMarkieCloud } from "../lib/server-origin";
import { DOC_TYPE_FILTERS, kindLabel, type DocTypeFilter, type RecentDoc } from "../lib/docs";
import { haptics } from "../lib/native";
import {
  PAGE_SIZE,
  agentBadge,
  displayName,
  filterRecent,
  mergeRecent,
  nextCursor,
  sectionRecent,
  sharedLabel,
  sharedOutIndex,
  sharedOutLabel,
  sharedOutRows,
  timeLabel,
  withPlatform,
  type RecentCursor,
  type RecentScope,
  type SharedOutDoc,
} from "../lib/recent";
import { Screen } from "../components/screen";
import { AlertIcon, ChevronRight, ClearIcon, GearIcon, PeopleIcon, PlusIcon, SearchIcon, SparkleIcon } from "../components/icons";
import { OfflineListNote, OfflineRowMark, useOffline } from "../components/offline-note";
import type { OfflineMark } from "../lib/offline-api";

interface RecentProps {
  api: ApiClient;
  onOpen: (doc: RecentDoc) => void;
  onSettings: () => void;
  onNew: () => void;
  /** Opens Requests: shares waiting for this account to accept their sender. */
  onRequests?: () => void;
  onUnauthorized: () => void;
  /** Bumped by the app when it returns to the foreground. */
  refreshKey: number;
}

type LoadState = { status: "loading" } | { status: "ready"; warning?: string } | { status: "error"; message: string };

// The last list this launch saw, so coming back from a document is instant.
let cached: { origin: string; docs: RecentDoc[]; sharedOut: SharedOutDoc[]; warning?: string } | null = null;

const SCOPES: { id: RecentScope; label: string }[] = [
  { id: "all", label: "All" },
  { id: "shared", label: "Shared with you" },
  { id: "mine", label: "Shared by me" },
];

export function RecentScreen({ api, onOpen, onSettings, onNew, onRequests, onUnauthorized, refreshKey }: RecentProps) {
  const warm = cached?.origin === api.origin ? cached : null;
  const [docs, setDocs] = useState<RecentDoc[]>(warm?.docs ?? []);
  const [cursor, setCursor] = useState<RecentCursor | null>(null);
  const pages = useRef(0);
  const listing = useRef<AbortController | null>(null);
  const [state, setState] = useState<LoadState>(warm ? { status: "ready", warning: warm.warning } : { status: "loading" });
  const [query, setQuery] = useState("");
  const [scope, setScope] = useState<RecentScope>("all");
  const [type, setType] = useState<DocTypeFilter>("all");
  const [loadingMore, setLoadingMore] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  // How many shares wait for this account to accept their sender. A server
  // from before requests answers 404, which is simply none.
  const [requestCount, setRequestCount] = useState(0);
  // Which documents are kept on this phone, and whether this list is.
  const offline = useOffline(api);
  // The documents this account owns that someone else can reach, with how
  // many people. A server from before the route answers 404, which is none.
  const [sharedOut, setSharedOut] = useState<SharedOutDoc[]>(warm?.sharedOut ?? []);
  // The two lists answer in either order, and each writes the warm copy.
  const sharedOutRef = useRef(sharedOut);

  const handleError = useCallback((error: unknown) => {
    if (error instanceof ApiError && error.status === 401) { onUnauthorized(); return; }
    setState({ status: "error", message: error instanceof Error ? error.message : "Couldn't load your documents." });
  }, [onUnauthorized]);

  const load = useCallback(async () => {
    listing.current?.abort();
    listing.current = new AbortController();
    const { signal } = listing.current;
    setCursor(null);
    setLoadingMore(false);
    try {
      // The platform client follows opaque cursors; classic rows page on demand.
      void api.shareRequests().then((listed) => { if (!signal.aborted) setRequestCount(listed.count); }, () => undefined);
      void api.sharedByMe().then((listed) => {
        if (signal.aborted) return;
        sharedOutRef.current = listed;
        setSharedOut(listed);
        if (cached?.origin === api.origin) cached = { ...cached, sharedOut: listed };
      }, () => undefined);
      const [classic, snapshots] = await Promise.allSettled([api.recent({ limit: PAGE_SIZE }), api.platformRecent(signal)]);
      if (signal.aborted) return;
      for (const result of [classic, snapshots]) {
        if (result.status === "rejected" && result.reason instanceof ApiError && result.reason.status === 401) throw result.reason;
      }
      if (classic.status === "rejected" && snapshots.status === "rejected") throw classic.reason;
      const page = classic.status === "fulfilled" ? classic.value : [];
      const next = withPlatform(page, snapshots.status === "fulfilled" ? snapshots.value : []);
      const warning = classic.status === "rejected" ? "Couldn't load Markdown and text documents."
        : snapshots.status === "rejected" ? "Couldn't load document snapshots, including Word files." : undefined;
      setDocs(next);
      pages.current = 1;
      setCursor(nextCursor(page));
      setNow(Date.now());
      setState({ status: "ready", warning });
      cached = { origin: api.origin, docs: next, sharedOut: sharedOutRef.current, warning };
    } catch (error) {
      if (!signal.aborted) handleError(error);
    }
  }, [api, handleError]);

  // Also when this phone made or changed a document behind the list: a
  // queued edit that went out, a second document from "Keep both".
  const changes = offline?.changes ?? 0;
  useEffect(() => {
    void load();
    return () => listing.current?.abort();
  }, [load, refreshKey, changes]);

  const loadMore = useCallback(async () => {
    const signal = listing.current?.signal;
    if (!signal || signal.aborted || !cursor || loadingMore || state.status !== "ready") return;
    setLoadingMore(true);
    try {
      const page = await api.recent({ limit: PAGE_SIZE, ...cursor });
      if (signal.aborted) return;
      const after = nextCursor(page);
      pages.current++;
      const stopped = after && (pages.current >= 100 || Date.parse(after.before) > Date.parse(cursor.before)
        || (after.before === cursor.before && after.beforeId <= cursor.beforeId));
      const warning = stopped ? "Only part of your document list could be loaded." : state.warning;
      setDocs((current) => {
        const next = mergeRecent(current, page);
        cached = { origin: api.origin, docs: next, sharedOut: sharedOutRef.current, warning };
        return next;
      });
      setCursor(stopped ? null : after);
      if (stopped) setState({ status: "ready", warning });
    } catch (error) {
      if (signal.aborted) return;
      if (error instanceof ApiError && error.status === 401) onUnauthorized();
      else {
        setCursor(null);
        setState({ status: "ready", warning: "Couldn't load older documents. The list is incomplete." });
      }
    } finally {
      if (!signal.aborted) setLoadingMore(false);
    }
  }, [api, cursor, loadingMore, state, onUnauthorized]);

  // Filtering can hide the last visible row, leaving no scroll event to request more.
  const searching = scope !== "mine" && (!!query.trim() || type !== "all" || scope === "shared");
  useEffect(() => {
    if (searching && cursor && !loadingMore) void loadMore();
  }, [searching, cursor, loadingMore, loadMore]);

  const sharedOutById = useMemo(() => sharedOutIndex(sharedOut), [sharedOut]);
  // "Shared by me" is the server's own list, so it is whole before Recent has paged to its oldest row.
  const mine = useMemo(() => sharedOutRows(sharedOut, docs, api.origin), [sharedOut, docs, api.origin]);
  const pool = scope === "mine" ? mine : docs;
  const visible = useMemo(() => filterRecent(pool, query, scope, type), [pool, query, scope, type]);
  const typesPresent = useMemo(() => new Set(pool.flatMap((doc) => [filterGroup(doc), doc.kind])), [pool]);
  const sections = useMemo(() => sectionRecent(visible, now), [visible, now]);
  const sharedCount = useMemo(() => docs.filter((doc) => doc.shared).length, [docs]);

  const header = (
    <div className="m-list-tools">
      <label className="m-search">
        <SearchIcon size={17} />
        <input
          type="search"
          placeholder="Search by name or person"
          aria-label="Search documents by name"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          enterKeyHint="search"
        />
        {query ? <button type="button" className="m-search-clear" aria-label="Clear search" onClick={() => setQuery("")}><ClearIcon size={17} /></button> : null}
      </label>
      <div className="m-segmented m-segmented-fit" role="tablist" aria-label="Which documents">
        {SCOPES.map(({ id, label }) => {
          const total = id === "shared" ? sharedCount : id === "mine" ? mine.length : 0;
          return (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={scope === id}
              className={scope === id ? "is-selected" : ""}
              onClick={() => { if (scope !== id) { haptics.selection(); setScope(id); } }}
            >
              {total ? `${label} (${total})` : label}
            </button>
          );
        })}
      </div>
      <div className="m-chips" role="radiogroup" aria-label="Type of document">
        {DOC_TYPE_FILTERS.filter((item) => item.id === "all" || item.id === type || typesPresent.has(item.id)).map((item) => (
          <button
            key={item.id}
            type="button"
            role="radio"
            aria-checked={type === item.id}
            className={`m-chip${type === item.id ? " is-selected" : ""}`}
            onClick={() => { if (type !== item.id) { haptics.selection(); setType(item.id); } }}
          >
            {item.label}
          </button>
        ))}
      </div>
    </div>
  );

  return (
    <Screen
      title="Recent"
      largeTitle
      header={header}
      actions={
        <>
          <button type="button" className="m-nav-icon" aria-label="New document" onClick={onNew}><PlusIcon size={24} /></button>
          <button type="button" className="m-nav-icon" aria-label="Settings" onClick={onSettings}><GearIcon size={23} /></button>
        </>
      }
      onRefresh={load}
      onNearEnd={cursor && !searching && scope !== "mine" ? () => void loadMore() : undefined}
    >
      {requestCount > 0 && onRequests ? (
        <button type="button" className="m-requests-entry" onClick={onRequests}>
          <PeopleIcon size={20} />
          <span className="m-requests-entry-text">{requestCount === 1 ? "1 person wants to share with you" : `${requestCount} requests to share with you`}</span>
          <span className="m-requests-badge" aria-label={`${requestCount} waiting`}>{requestCount}</span>
          <ChevronRight size={18} />
        </button>
      ) : null}
      <OfflineListNote offline={offline} />
      {state.status === "loading" && docs.length === 0 ? <ListSkeleton /> : null}
      {state.status === "error" && docs.length === 0 ? (
        <div className="m-empty" role="alert">
          <AlertIcon size={30} />
          <h2>Couldn&apos;t load your documents</h2>
          <p>{state.message}</p>
          <button type="button" className="m-button m-button-secondary" onClick={() => { setState({ status: "loading" }); void load(); }}>Try again</button>
        </div>
      ) : null}
      {state.status === "error" && docs.length > 0 ? <p className="m-inline-error" role="status">{state.message} Pull down to try again.</p> : null}
      {state.status === "ready" && state.warning ? (
        <div className="m-inline-error" role="status">
          <p>{state.warning}</p>
          <button type="button" className="m-button m-button-secondary" onClick={() => void load()}>Retry</button>
        </div>
      ) : null}
      {state.status === "ready" && !state.warning && docs.length === 0 ? (
        <div className="m-empty">
          <SparkleIcon size={30} />
          <h2>No documents yet</h2>
          <p>Documents you save to {isMarkieCloud(api.origin) ? "Markie Cloud" : "this server"}, and the ones your agents make for you, show up here.</p>
          <button type="button" className="m-button m-button-primary" onClick={onNew}><PlusIcon size={20} />New document</button>
        </div>
      ) : null}
      {state.status === "ready" && !state.warning && docs.length > 0 && visible.length === 0 && !(searching && cursor) ? (
        <div className="m-empty m-empty-compact">
          <h2>{query || type !== "all" ? "No matches" : scope === "mine" ? "Nothing shared by you yet" : "Nothing shared with you yet"}</h2>
          <p>{query ? `No document names match "${query}".` : type !== "all" ? "No documents of that type here." : scope === "mine" ? "When you share a document with someone, it appears here." : "When someone shares a document with this account, it appears here."}</p>
        </div>
      ) : null}
      {sections.map((section) => (
        <section key={section.title} className="m-list-section" aria-label={section.title}>
          <h2 className="m-list-heading">{section.title}</h2>
          <ul className="m-list">
            {section.docs.map((doc) => <DocRow key={`${doc.store}:${doc.id}`} doc={doc} sharedOut={doc.store === "docs" ? sharedOutById.get(doc.id) : undefined} now={now} onOpen={onOpen} mark={doc.store === "docs" ? offline?.marks.get(doc.id) : undefined} />)}
          </ul>
        </section>
      ))}
      {loadingMore ? <div className="m-list-more"><span className="m-spinner" aria-hidden="true" /><span className="m-visually-hidden" role="status">Loading more</span></div> : null}
    </Screen>
  );
}

function DocRow({ doc, sharedOut, now, onOpen, mark }: { doc: RecentDoc; sharedOut?: SharedOutDoc; now: number; onOpen: (doc: RecentDoc) => void; mark?: OfflineMark }) {
  const badge = agentBadge(doc);
  // Shared with this account, or owned and shared with others: never both.
  const shared = sharedLabel(doc) ?? sharedOutLabel(sharedOut);
  return (
    <li>
      <button type="button" className="m-row" onClick={() => onOpen(doc)}>
        <DocumentFormatMark format={doc.kind} size="sm" />
        <span className="m-row-main">
          <span className="m-row-title">{displayName(doc.name)}</span>
          <span className="m-row-meta">
            {badge ? <span className="m-badge m-badge-agent"><SparkleIcon size={11} />{badge}</span> : null}
            {shared ? <span className="m-row-shared"><PeopleIcon size={13} /><span>{shared}</span></span> : null}
            {!badge && !shared ? <span className="m-row-kind">{kindLabel(doc)}</span> : null}
          </span>
        </span>
        <OfflineRowMark mark={mark} />
        <span className="m-row-time">{timeLabel(doc.updatedAt, now)}</span>
        <ChevronRight size={16} className="m-row-chevron" />
      </button>
    </li>
  );
}

function ListSkeleton() {
  return (
    <div className="m-skeleton" aria-busy="true" aria-label="Loading documents">
      {Array.from({ length: 7 }, (_, index) => (
        <div key={index} className="m-skeleton-row">
          <span className="m-skeleton-icon" />
          <span className="m-skeleton-lines"><span style={{ width: `${62 - (index % 3) * 12}%` }} /><span style={{ width: `${34 + (index % 2) * 10}%` }} /></span>
        </div>
      ))}
    </div>
  );
}

/** Forget the warm list, so another account never sees this one's names. */
export function clearRecentCache(): void {
  cached = null;
}
