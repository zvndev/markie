import { lazy, Suspense, useState, useCallback, useEffect, useLayoutEffect, useMemo, useRef } from "react";
import type { DocumentShellState } from "@/lib/document-shell";
import type { EditableDocumentFormat } from "@/lib/document-session";
import type { LibraryRecord } from "@/lib/document-library";
import documentMenuCommands from "../../electron/document-menu-commands.json";
import { Toolbar } from "@/components/toolbar";
import { preloadSourceEditor, SourceEditor } from "@/components/source-editor";
import { RichView, type FlushRich } from "@/components/rich-view";
import { FormatRail } from "@/components/format-rail";
import { RichSectionRail } from "@/components/section-rail";
import { DocToolbar, executeDocToolbarAction, setDocToolbarStyle } from "@/components/doc-toolbar";
import type { FormattingAction } from "@/lib/format-controls";
import {
  appearanceKey,
  appearanceVars,
  DEFAULT_APPEARANCE,
  normalizeAppearance,
  stepWidth,
  stepZoom,
  type DocAppearance,
} from "@/lib/doc-appearance";
import { createPinchZoom } from "@/lib/document-zoom";
import { StatsPanel } from "@/components/stats-panel";
import type { Editor as TipTapEditor } from "@tiptap/react";
import { formatMarkdownTables } from "@/lib/format-tables";
import { csvToMarkdownTable, csvDropsContent, markdownTableToCSV } from "@/lib/csv";
import { isCsvName, plainEditorText, restoreTextShape } from "@/lib/csv-table";
import { CsvTable, type CsvView } from "@/components/csv-table/csv-table";
import { classifyDocumentFormat } from "@/lib/document-formats";
import { CommandPalette } from "@/components/command-palette";
import { LiveDocsPreviewPanel } from "@/components/live-docs-preview-panel";
import type { LiveDocsShell } from "@/components/live-docs/live-docs-area";
import { ShortcutsHelp } from "@/components/shortcuts-help";
import { Settings, type SettingsSection } from "@/components/settings";
import { Library } from "@/components/library";
import { NewDocumentModal } from "@/components/new-document-modal";
import { GlobalSearch } from "@/components/global-search";
import { ActivityBar } from "@/components/activity-bar";
import { RichPaneError } from "@/components/rich-pane-error";
import {
  formatRailDisabled,
  isPanelView,
  selectLeftView,
  showFormatRail,
  showSidePanel,
  type LeftView,
} from "@/lib/left-rail";
import { ShareDialog } from "@/components/share-dialog";
import { ShareGate } from "@/components/share-gate";
import {
  ShareBanner,
  LiveFileRefusalNote, LiveSourceBanner, LiveUnavailableNote,
  UpdateStrip,
} from "@/components/share-banner";
import { LIVE_FILE_REFUSAL_NOTE, liveOutputNote, richRoomCannotCarry, type LiveOutputAction } from "@/lib/live-room-carry";
import { ConflictDialog } from "@/components/conflict-dialog";
import { TextCollabEditor } from "@/components/text-collab-editor";
import { DiskChangeStrip, DiskConflictDialog } from "@/components/disk-change";
import { DraftStrip } from "@/components/draft-strip";
import { LargeDocStrip, TooLargeStrip } from "@/components/large-doc";
import {
  LARGE_DOC_BYTES,
  MAX_DOC_BYTES,
  measureBytes,
  tierForSize,
  type DocTier,
  type RefusalVerb,
} from "@/lib/doc-tiers";
import { isTooLarge, type OpenResult, type TooLargePayload } from "@/lib/electron";
import { HistoryDialog } from "@/components/history-dialog";
import { diskChangeKind } from "@/lib/disk-change";
import { ErrorBoundary } from "@/components/error-boundary";
import { RichLossBanner, RichPreparingNote } from "@/components/rich-guard";
import { useRichSafety } from "@/lib/use-rich-safety";
import { AgentsDialog } from "@/components/agents-dialog";
import { UpdateToast } from "@/components/update-toast";
import { LocalComments } from "@/components/local-comments";
import { isCommentableDoc } from "@/lib/local-comments";
import { nightlyFeaturesEnabled } from "@/lib/nightly";
import { FindBar } from "@/components/find-bar";
import { richFindTarget } from "@/lib/rich-find";
import type { SourceHandle } from "@/lib/source-handle";
import { undoTargetFor } from "@/lib/undo-target";
import { TerminalPanel } from "@/components/terminal-panel";
import { TERMINAL_ENABLED } from "@/lib/features";
import {
  applyColorMode,
  applyTemplate,
  getColorMode,
  watchSystemColorMode,
} from "@/lib/color-mode";
import {
  adoptAuthToken,
  collabWsBase,
  getAuthToken,
  getServerURL,
  pushSyncConfig,
  sharesClient,
} from "@/lib/auth-client";
import { resolveAuthDeepLink } from "@/lib/auth-state";
import {
  authStoreFor,
  collabWsBaseFor,
  getServerToken,
  isPrimaryServer,
  pushServerSessions,
  setServerToken,
  sharesClientFor,
} from "@/lib/server-sessions";
import { authStore, useAuth } from "@/lib/auth-store";
import { markWelcomeSeen, shouldShowWelcome } from "@/lib/first-run";
import { WELCOME_DOC } from "@/lib/welcome-doc";
import { SignInDialog } from "@/components/sign-in";
import type { SignInReason } from "@/lib/auth-errors";
import { colorForName, type CollabConfig, type PeerUser } from "@/lib/collab";
import {
  canEditDocument,
  isReadOnlyShare,
  roleFor,
  shareBannerFor,
  type ShareRoleState,
} from "@/lib/share-role";
import {
  pullCloudThemes,
  pushCloudThemes,
  getDocLook,
  type DocLook,
} from "@/lib/theme-sync";
import type { ThemeTokens } from "@/lib/theme";
import { activeMarkdownStyle, applyMarkdownStyle, markdownStyleStoreOf, MARKDOWN_STYLE_PRESETS } from "@/lib/markdown-style";
import { applyMarkdownStyleChoice } from "@/lib/markdown-style-store";
import { pinnedLookTokens } from "@/lib/pinned-look";
import type { AppCommand } from "@/lib/commands";
import {
  applyTheme,
  findTheme,
  loadThemeStore,
  THEME_TEMPLATES,
} from "@/lib/theme";
import {
  getElectronAPI,
  getSafeAPI,
  type DocUpdate,
  type FilePayload,
  type LiveDocsPreviewChoice,
  type SaveResult,
} from "@/lib/electron";
import { pathDirname, sameDocumentPath } from "@/lib/path-utils";
import { setAssetDocPath } from "@/lib/asset-url";
import { opensAsDocument } from "@/lib/attach";
import { useDocument, type EditInput } from "@/lib/use-document";
import { useSaveGuard, type SaveGuard } from "@/lib/use-save-guard";
import { useDocumentExport } from "@/lib/use-export";
import { exportFormatsFor } from "@/lib/export-formats";

// How long after the last edit the document's size is measured again (see the
// re-tiering effect in Home).
const EDIT_TIER_DELAY_MS = 500;
const FORMAT_MENU_ACTIONS: Readonly<Record<string, FormattingAction>> = {
  "format-bold": "bold", "format-italic": "italic", "format-underline": "underline", "format-strike": "strike", "format-clear": "clear",
  "format-bullets": "bullet", "format-numbering": "ordered", "format-align-left": "align-left", "format-align-center": "align-center", "format-align-right": "align-right",
};
const FORMAT_MENU_STYLES: Readonly<Record<string, string>> = { "format-normal": "paragraph", "format-heading-1": "h1", "format-heading-2": "h2", "format-heading-3": "h3" };

type ViewMode = "edit" | "preview" | "split";

// A CSV is held as the text it is on disk and shown as a table (CsvTable).
// It is never turned into Markdown on the way in or back on the way out.
const isCSVName = (name: string | null) => isCsvName(name);
const isMarkdownName = (name: string | null) => !!name && /\.(?:md|markdown|mdx)$/i.test(name);
// "Trip notes.md" becomes "Trip notes.wd"; an untitled document becomes "Untitled.wd".
const interactiveCopyName = (name: string | null) => `${(name ?? "").replace(/\.(?:md|markdown|mdx)$/i, "").trim() || "Untitled"}.wd`;
const isPlainTextName = (name: string | null) => !!name && classifyDocumentFormat(name).kind === "text";

// What handleSave returns when a write was refused because the file moved
// underneath it. Not an error to show: the strip is already saying it.
const DISK_CHANGED = "changed-on-disk";

// A short, stable fingerprint of the collab token, so the RichView key changes
// when the token is rotated (revoke-and-reissue keeps the same doc id) without
// putting the token itself into a DOM key.
const tokenTag = (token: string) => {
  let h = 5381;
  for (let i = 0; i < token.length; i++) h = ((h * 33) ^ token.charCodeAt(i)) >>> 0;
  return h.toString(36);
};

const DocumentEditor = lazy(() => import("@/components/document-workspace-host").then((module) => ({ default: module.DocumentWorkspaceHost })));
// The Live Docs area (super-nightly, step M3), loaded the first time it opens.
const LiveDocsArea = lazy(() => import("@/components/live-docs/live-docs-area").then((module) => ({ default: module.LiveDocsArea })));
// The palette while the Live Docs area shows: commands that need no document
// on screen. New documents (new-*) and themes (theme-*) are kept as well.
const LIVE_DOCS_COMMANDS = new Set(["open", "private-vault", "save", "palette", "terminal", "theme-settings", "settings", "agents", "default-apps", "global-search", "library", "browse", "cloud", "skills", "new-file", "shortcuts", "live-docs", "live-docs-preview"]);
const DocumentCloudLibrary = lazy(() => import("@/components/document-cloud-library").then((module) => ({ default: module.DocumentCloudLibrary })));
// Lazy: it renders through the export pipeline, which stays off the launch path.
const VersionHistoryView = lazy(() => import("@/components/version-history-view").then((module) => ({ default: module.VersionHistoryView })));
const CLOUD_HANDOFF_ERROR = "Recovery did not finish. The cloud document was not opened.";
interface CloudHandoff {
  id: string;
  source: Pick<DocumentShellState, "selectedId" | "name" | "hasSession">;
  accountId: string | null;
  markdown: { path: string | null; name: string | null; content: string };
  prepared: boolean;
}

export default function Home({ documentsEnabled = false }: { documentsEnabled?: boolean } = {}) {
  const [documentsOpen, setDocumentsOpen] = useState(false);
  const [nativeDocumentRequest, setNativeDocumentRequest] = useState(0);
  const handledNativeRequest = useRef(0);
  const requestNativeDocument = useCallback(() => setNativeDocumentRequest((value) => value + 1), []);
  const [closingWindow, setClosingWindow] = useState(false);
  const closeGeneration = useRef(0);
  const documentsOpenRef = useRef(false);
  // The Live Docs area (super-nightly, step M3) is a third pane. While it
  // shows, the Markdown and documents panes stay mounted behind `inert`, and
  // no command meant for them reaches them: each route below asks
  // liveDocsOpenRef first.
  const [liveDocsAreaAvailable] = useState(() => nightlyFeaturesEnabled() && !!getElectronAPI()?.liveDocsProjects);
  const [liveDocsOpen, setLiveDocsOpen] = useState(false);
  const liveDocsOpenRef = useRef(false);
  const [liveDocsMounted, setLiveDocsMounted] = useState(false);
  const [liveDocsShell, setLiveDocsShell] = useState<LiveDocsShell | null>(null);
  const liveDocsShellRef = useRef<LiveDocsShell | null>(null);
  const updateLiveDocsShell = useCallback((shell: LiveDocsShell | null) => { liveDocsShellRef.current = shell; setLiveDocsShell(shell); }, []);
  // Leaving only hides the area: its project and unsaved tabs stay mounted,
  // and the window close checks them.
  const leaveLiveDocs = useCallback(() => {
    if (!liveDocsOpenRef.current) return;
    liveDocsOpenRef.current = false; setLiveDocsOpen(false);
  }, []);
  const [documentShell, setDocumentShell] = useState<DocumentShellState | null>(null);
  const documentShellRef = useRef<DocumentShellState | null>(null);
  const [cloudHandoff, setCloudHandoff] = useState<CloudHandoff | null>(null);
  const cloudHandoffRef = useRef<CloudHandoff | null>(null);
  useEffect(() => () => { cloudHandoffRef.current = null; }, []);
  const updateDocumentShell = useCallback((state: DocumentShellState | null) => { documentShellRef.current = state; setDocumentShell(state); }, []);
  const leaveDocuments = useCallback(async () => {
    // Every caller is about to show the Markdown pane.
    leaveLiveDocs();
    if (!documentsOpenRef.current) return true;
    if (!await documentShellRef.current?.prepareLeave()) return false;
    documentsOpenRef.current = false; setDocumentsOpen(false);
    return true;
  }, [leaveLiveDocs]);
  // The confirmed account, for the surfaces that keep state per account. The
  // Library's own signedIn only says main holds a token, which stays true
  // when one account's token is replaced by another's.
  const { user: account } = useAuth();

  // One owner for the buffer, its path, and whether it is dirty, so autosave,
  // drafts, and flush-on-transition attach to one place instead of five
  // useStates whose invariants nothing enforced. The transitions come out by
  // name because they are stable while the values are not: a callback that
  // writes the buffer has to keep its identity, or effects keyed on it re-run
  // in the middle of an edit.
  const doc = useDocument();
  const { content, fileName, filePath, isDirty } = doc;
  const { edit: editDoc, applyExternal: applyExternalDoc, load: loadDoc, reset: resetDoc, markSaved, setLocation } = doc;
  const { latest: latestContent } = doc;
  const [booted, setBooted] = useState(false);
  const [preferredMode, setMode] = useState<ViewMode>("preview");
  // A CSV has no rich pane either: its one pane is the table, with the file's
  // own text a switch away.
  const csvFile = isCSVName(fileName);
  const [csvView, setCsvView] = useState<CsvView>("table");
  const plainText = isPlainTextName(fileName) || csvFile;
  const mode: ViewMode = plainText ? "edit" : preferredMode;
  const [isDragging, setIsDragging] = useState(false);
  const [showStats, setShowStats] = useState(false);
  const [showPalette, setShowPalette] = useState(false);
  const [showHelp, setShowHelp] = useState(false);
  const [showTheme, setShowTheme] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [showNewDocument, setShowNewDocument] = useState(false);
  const [showSearch, setShowSearch] = useState(false);
  // Live Docs preview (super-nightly, step M1). The folder lives in the main
  // process; this holds only what the picker answered, for the panel.
  const [liveDocsPreviewAvailable] = useState(() => nightlyFeaturesEnabled() && !!getElectronAPI()?.liveDocsPreview);
  const [liveDocsChoice, setLiveDocsChoice] = useState<{ id: number; choice: LiveDocsPreviewChoice } | null>(null);
  const [settingsSection, setSettingsSection] = useState<SettingsSection | undefined>(undefined);
  // Non-null while a gated surface is asking for a session; the value is what
  // it wants the session for, which is what the dialog puts at the top.
  const [signInReason, setSignInReason] = useState<SignInReason | null>(null);
  const [showLibrary, setShowLibrary] = useState(false);
  // which side-panel view the left rail has selected
  const [leftView, setLeftView] = useState<LeftView>("library");
  const leftViewRef = useRef<LeftView>("library");
  const [showTerminal, setShowTerminal] = useState(false);
  // Latches on the first open. Hiding the terminal must not unmount it — that
  // kills the shells and whatever they were running.
  const [terminalMounted, setTerminalMounted] = useState(false);
  const [richEditor, setRichEditor] = useState<TipTapEditor | null>(null);
  const [sourceHandle, setSourceHandle] = useState<SourceHandle | null>(null);
  const [showFind, setShowFind] = useState(false);
  // Find works on text, so it brings a CSV's text forward; a newly opened
  // CSV starts as its table again.
  useEffect(() => { if (showFind && csvFile) setCsvView("text"); }, [showFind, csvFile]);
  useEffect(() => { setCsvView("table"); }, [filePath]);
  const openLiveDocs = useCallback(() => {
    if (!liveDocsAreaAvailable) return;
    liveDocsOpenRef.current = true; setLiveDocsOpen(true); setLiveDocsMounted(true);
    setShowFind(false);
    // The area has its own file tree, and the Cloud page would cover it.
    setShowLibrary(false);
  }, [liveDocsAreaAvailable]);
  // Menu Undo and Redo while the area shows: a focused text field keeps its
  // own history, and otherwise the open file's editor takes it.
  const liveDocsUndoRedo = useCallback((direction: "undo" | "redo") => {
    if (document.querySelector('.markie-shell[inert], [role="dialog"][aria-modal="true"]')) return;
    if (undoTargetFor(document.activeElement, { hasSource: true }) === "native") { document.execCommand(direction); return; }
    liveDocsShellRef.current?.[direction]();
  }, []);
  const [findWithReplace, setFindWithReplace] = useState(false);
  // In Split both panes are on screen, so find follows the one you last
  // touched. In the single-pane modes there is nothing to choose between.
  const [lastPane, setLastPane] = useState<"rich" | "source">("rich");
  // How this document is displayed. Never written to the file — markdown has no
  // way to say "Charter at 17px", and inventing one would mean putting HTML in
  // somebody's notes.
  const [appearance, setAppearance] = useState<DocAppearance>(DEFAULT_APPEARANCE);
  // bumps when auth changes out-of-band (deep-link sign-in) so account UI refreshes
  // bumps to refresh the Library panel (file opened/saved, sync changed)
  const [libRefreshKey, setLibRefreshKey] = useState(0);
  const [showShare, setShowShare] = useState(false);
  const [canShare, setCanShare] = useState(false);
  // Manage sharing on an arbitrary owned doc (from the Cloud page's "Shared by me"),
  // independent of whichever doc is currently open.
  const [manageShare, setManageShare] = useState<{ docId: string; name: string } | null>(null);
  const [showAgents, setShowAgents] = useState(false);
  // True while the Agents dialog shows a new agent token that has not been
  // copied. A document opening (a local agent calling markie_open_in_markie)
  // must not close the dialog over a secret that cannot be shown again.
  const agentSecretShownRef = useRef(false);
  const [collabCfg, setCollabCfg] = useState<CollabConfig | null>(null);
  // What the server says this user may do with the open document, plus who
  // shared it. "local" until a cloud copy is found, "checking" until the server
  // answers. Everything that can write to the document reads this.
  const [roleState, setRoleState] = useState<ShareRoleState>("local");
  const [sharedBy, setSharedBy] = useState<string | null>(null);
  // The one place a document-level failure can be said out loud: a copy that
  // could not be written, an export the main process refused, a Save As that
  // silently reshaped the file. Shown on the banner; there is no toast system.
  const [forkError, setForkError] = useState<string | null>(null);
  // The rich pane's debounced serializer, so a save or an export can settle it
  // before reading the document rather than writing what it said 250 ms ago.
  const flushRichRef = useRef<FlushRich | null>(null);
  const handleFlushReady = useCallback((f: FlushRich | null) => {
    flushRichRef.current = f;
  }, []);
  // The server has a newer snapshot of the open document. Null when it does not.
  const [updateWaiting, setUpdateWaiting] = useState<DocUpdate | null>(null);
  const [updateBusy, setUpdateBusy] = useState(false);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [showConflict, setShowConflict] = useState(false);
  // Set when something else edited the open file. Holds the new on-disk text so
  // a reload does not have to go back to the filesystem and race the next edit.
  const [diskChange, setDiskChange] = useState<{ content: string; size?: number } | null>(null);
  const [showDiskConflict, setShowDiskConflict] = useState(false);
  // The open document's size tier (src/lib/doc-tiers.ts): its size while a
  // large document is open in Source view, and the last file main refused.
  const [largeDocSize, setLargeDocSize] = useState<number | null>(null);
  const [refusedDoc, setRefusedDoc] = useState<{ name: string; size: number; verb?: RefusalVerb } | null>(null);
  const largeDocRef = useRef(false);
  // The tier itself, kept apart from the boolean because an edit can carry
  // a document past the cap as well as past the large line, and the
  // re-tiering effect below has to tell those apart.
  const tierRef = useRef<DocTier>("ok");
  const modeRef = useRef<ViewMode>("preview");
  // The mode a large document displaced, given back with the next ordinary one.
  const modeBeforeLargeRef = useRef<ViewMode | null>(null);
  useEffect(() => {
    modeRef.current = mode;
  }, [mode]);
  // View menu, palette and shortcut requests share the same size/literal-text
  // guard. The document strip explains source-only limitations.
  const requestMode = useCallback((m: ViewMode) => {
    if ((largeDocRef.current || plainText) && m !== "edit") return;
    setMode(m);
  }, [plainText]);
  const [showHistory, setShowHistory] = useState(false);
  const [peers, setPeers] = useState<PeerUser[]>([]);
  const [liveStatus, setLiveStatus] = useState<
    "connecting" | "connected" | "disconnected"
  >("disconnected");
  // The runtime behind the live session could not load for this document
  // (src/lib/collab-loader.ts). The page leaves live mode for it: a solo
  // editor under a live-session flag would have its saves skip the cloud
  // push (handleSave trusts the update log while live), and the source pane
  // would stay read-only for a session that is not there.
  const [liveUnavailable, setLiveUnavailable] = useState(false);
  const liveUnavailableRef = useRef(false);
  // Owner-pinned theme on the open shared doc (non-owners only)
  // The look is the theme tokens and the Markdown style beside them.
  const [enforcedLook, setEnforcedLook] = useState<DocLook | null>(null);
  const enforcedTheme: ThemeTokens | null = enforcedLook?.tokens ?? null;

  useEffect(() => {
    leftViewRef.current = leftView;
  }, [leftView]);

  useEffect(() => {
    if (showTerminal) setTerminalMounted(true);
  }, [showTerminal]);

  // Latest open-doc path + content, read by palette command closures without
  // rebuilding the command list on every keystroke.
  const docRef = useRef({ filePath, fileName, content, isDirty, savedContent: doc.savedContent });
  useEffect(() => {
    docRef.current = { filePath, fileName, content, isDirty, savedContent: doc.savedContent };
  }, [filePath, fileName, content, isDirty, doc.savedContent]);

  // Which document is on screen, so `![](demo/shot.png)` resolves against the
  // folder the file came from instead of against the app's origin, and so a
  // picture main cannot find on this disk is looked for on this document's
  // cloud copy rather than on a neighbour's. Set before paint: an effect that
  // ran after would render every image once against the wrong base and only
  // then correct itself.
  useLayoutEffect(() => {
    setAssetDocPath(filePath ?? null);
  }, [filePath]);

  // Whether rich edits may reach this document. Rendering rich is always safe,
  // so the verdict is resolved after first paint rather than on the open path;
  // until it lands, rich is read-only and Source is byte-faithful as ever.
  const {
    assess: assessRichSafety,
    skip: skipRichSafety,
    override: overrideRichSafety,
    risks: richLossy,
    blocked: richBlocked,
    armed: richArmed,
    preparing: richPreparing,
  } = useRichSafety();

  // What the server says this user may do with the open document. Read by the
  // panes, the format rail, and the autosave gate alike.
  const docEditable = canEditDocument(roleState);
  // The save machinery is built further down, because it needs handleSave.
  // Everything declared up here that has to reach it goes through this ref.
  const saveGuardRef = useRef<Pick<SaveGuard, "cancel" | "settle">>({
    cancel: () => {},
    settle: async () => {},
  });
  // Everything that must land before the buffer is replaced or the window
  // dies. Never allowed to throw: a transition the user cannot complete is
  // worse than a save that did not, and the draft journal holds the rest.
  const settleDocument = useCallback(() => saveGuardRef.current.settle(), []);

  // Only the newest resolution may write state. Role now decides whether the
  // document can be edited, so a slow answer for the previous file landing on
  // this one would be worse than stale: it could unlock a doc it never read.
  const collabRunRef = useRef(0);

  // Resolve the open doc's share role, and with it whether the doc goes live: a
  // doc is live when it's cloud-synced, we're signed in, and at least one other
  // person has been invited. Re-checked on file open, sign-in changes, sync
  // changes, and share-list changes.
  const refreshCollab = useCallback(() => {
    const api = getElectronAPI();
    const run = ++collabRunRef.current;
    const superseded = () => run !== collabRunRef.current;
    const entryPromise =
      api?.registryGet && filePath
        ? api.registryGet(filePath)
        : Promise.resolve(null);
    entryPromise
      .then(async (entry) => {
        const cid = entry?.cloud_doc_id ?? null;
        // The document's own server, and that server's session. Markie Cloud
        // (null) is the primary one.
        const server = entry?.cloud_origin && !isPrimaryServer(entry.cloud_origin) ? entry.cloud_origin : null;
        const token = server ? getServerToken(server) : getAuthToken();
        if (superseded()) return;
        setCanShare(!!cid && !!token);
        if (!cid || !token) {
          // No cloud copy: a plain local file, with nothing to enforce.
          setRoleState("local");
          setSharedBy(null);
          setCollabCfg(null);
          setEnforcedLook(null);
          return;
        }
        // There is a cloud copy, so the server owns the answer to "may I edit
        // this". The document stays read-only until it answers: assuming yes is
        // how a viewer got to type into a doc their edits could never reach.
        setRoleState("checking");
        const { user: me } = await (server ? authStoreFor(server) : authStore).ready();
        const shares = server ? sharesClientFor(server) : sharesClient;
        const [access, members] = me
          ? await Promise.all([shares.access(cid), shares.list(cid)])
          : [null, null];
        if (superseded()) return;
        // Owners are deliberately absent from the member list, so ownership
        // comes from the access summary the server computes for us.
        const ownerId = access?.role === "owner" ? me?.id ?? null : null;
        const role = roleFor(members, me?.id ?? null, ownerId);
        setRoleState(role);
        // Remember it: Markie is local-first, so the next launch may have no
        // network, and a role we already proved should survive that.
        if (filePath && me)
          void api?.registrySetRole?.({ path: filePath, role, userId: me.id });
        // Same answer, same doc: the sync engine can now refuse a push the
        // server would only reject.
        api?.syncDocRole?.({ cloudId: cid, role, ...(server ? { server } : {}) });
        // Members read with the owner's pinned theme when one is set;
        // the owner always keeps their own live theme. Pinned themes live on
        // Markie Cloud only.
        if (!server && members?.some((m) => m.user_id === me?.id)) {
          getDocLook(cid).then((look) => {
            if (!superseded()) setEnforcedLook(look);
          });
        } else {
          setEnforcedLook(null);
        }
        // Only a viewer sees the banner, so only a viewer needs the name on it.
        if (isReadOnlyShare(role)) {
          api
            ?.libraryState?.()
            .then((state) => {
              if (superseded()) return;
              setSharedBy(
                state.items.find((i) => i.cloudId === cid && (i.server ?? null) === server)?.sharedBy ?? null
              );
            })
            // A missing name costs the banner one clause; it must not cost the
            // banner itself.
            .catch(() => {});
        } else {
          setSharedBy(null);
        }
        // No live session for a large document (enterTier): Source is
        // read-only under one, and the rich pane that would carry it never
        // mounts, so a session would only lock the owner out of their file.
        // Plain text goes live through its own text pane (Y.Text), so it is
        // no longer excluded here.
        // A CSV syncs as a file: the server keeps no text room for one, and a
        // rich room would rewrite it as a paragraph.
        if (isCsvName(filePath) || largeDocRef.current || liveUnavailableRef.current || !me || !members || members.length === 0) {
          setCollabCfg(null);
          return;
        }
        const readonly = isReadOnlyShare(role);
        const display = me.name || me.email;
        setCollabCfg((prev) =>
          prev &&
          prev.docId === cid &&
          prev.readonly === readonly &&
          prev.token === token
            ? prev
            : {
                docId: cid,
                wsBase: server ? collabWsBaseFor(server) : collabWsBase(),
                token,
                // The same server and session the role came from.
                fetchTicket: () => shares.collabTicket(cid),
                user: { name: display, color: colorForName(display) },
                readonly,
              }
        );
      })
      .catch(async () => {
        if (superseded()) return;
        // We could not reach the server. Carrying the *previous document's*
        // answer over would hand someone else's edit rights to this file, so
        // that is never an option. But a role this document already proved is
        // still the best evidence we have, and being offline is an ordinary
        // state for a local-first app: without this, a dropped connection locks
        // every synced document the user owns behind a view-only banner.
        const remembered = filePath
          ? await getElectronAPI()?.registryGet?.(filePath).catch(() => null)
          : null;
        if (superseded()) return;
        const known = remembered?.share_role;
        const trusted =
          known === "owner" || known === "editor" || known === "viewer"
            ? known
            : null;
        setRoleState(trusted ?? "unreachable");
        // The sync engine needs the same answer, or a remembered viewer would
        // keep queueing pushes offline that the server only rejects later.
        if (trusted && remembered?.cloud_doc_id) {
          getElectronAPI()?.syncDocRole?.({
            cloudId: remembered.cloud_doc_id,
            role: trusted,
            ...(remembered.cloud_origin && !isPrimaryServer(remembered.cloud_origin) ? { server: remembered.cloud_origin } : {}),
          });
        }
        setSharedBy(null);
        setCollabCfg(null);
        setEnforcedLook(null);
      });
  }, [filePath]);

  useEffect(() => {
    refreshCollab();
  }, [refreshCollab]);

  // Latest refreshCollab, readable from the once-registered deep-link listener
  const refreshCollabRef = useRef(refreshCollab);
  useEffect(() => {
    refreshCollabRef.current = refreshCollab;
  }, [refreshCollab]);

  // ── Sync down ────────────────────────────────────────────────────────────
  // Markie already knew when the server was ahead: libraryState computes
  // "behind". It just never told anyone unless they happened to open the
  // Library. This asks on its own and puts the answer above the document.
  //
  // A live collab session is excluded on purpose: there the Yjs room is the
  // transport, updates arrive continuously, and the snapshot version moving is
  // not news anyone needs a strip about.
  //
  // The same request also says what the account's document list looks like,
  // so it doubles as the Library's ear on the server: a document synced from
  // another machine shows up here without anyone reopening the panel. That
  // part runs with no document open too.
  const listingRef = useRef<string | null>(null);
  const landedRef = useRef("");
  const checkUpdates = useCallback(() => {
    const api = getElectronAPI();
    if (!api?.docCheckUpdates) {
      setUpdateWaiting(null);
      return;
    }
    const wantStrip = !!filePath && !collabCfg;
    if (!wantStrip) setUpdateWaiting(null);
    api
      .docCheckUpdates()
      .then((res) => {
        const updates = Array.isArray(res?.updates) ? res.updates : [];
        if (wantStrip) setUpdateWaiting(updates.find((u) => u.path === filePath) ?? null);
        // A document that landed from another machine is a new file here, and
        // the Library should show it as one. Main reports a landing once; the
        // comparison is so a repeat could never turn a refresh into a loop.
        const landedNow = (Array.isArray(res?.landed) ? res.landed : []).map((d) => d.path).join("\n");
        const landed = landedNow !== "" && landedNow !== landedRef.current;
        landedRef.current = landedNow;
        const listing = typeof res?.listing === "string" ? res.listing : null;
        // A list we never received says nothing. The first one seen is the
        // baseline: the Library fetched its own on mount.
        if (listing === null) return;
        if (landed || (listingRef.current !== null && listingRef.current !== listing)) {
          setLibRefreshKey((k) => k + 1);
        }
        listingRef.current = listing;
      })
      // A background check that fails means no strip appears, which is exactly
      // the state before the check ran. It must never interrupt writing.
      .catch(() => {});
  }, [filePath, collabCfg]);

  useEffect(() => {
    setUpdateWaiting(null);
    setUpdateError(null);
    checkUpdates();
  }, [checkUpdates]);

  // Every Library refresh re-reads the list, so the baseline is whatever the
  // panel just saw and nothing synced in the meantime slips between the two.
  useEffect(() => {
    if (libRefreshKey === 0) return;
    checkUpdates();
  }, [libRefreshKey, checkUpdates]);

  // On focus and on a timer, but only while the window is focused: the answer
  // is only ever acted on by someone looking at the screen, so a backgrounded
  // Markie should make no requests at all.
  useEffect(() => {
    let timer: ReturnType<typeof setInterval> | null = null;
    const start = () => {
      if (timer) return;
      timer = setInterval(checkUpdates, 60_000);
    };
    const stop = () => {
      if (timer) clearInterval(timer);
      timer = null;
    };
    const onFocus = () => {
      checkUpdates();
      start();
    };
    window.addEventListener("focus", onFocus);
    window.addEventListener("blur", stop);
    if (document.hasFocus()) start();
    return () => {
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", stop);
      stop();
    };
  }, [checkUpdates]);

  // The cap, checked before any text replaces the buffer. Main refuses a file
  // it would have had to read; this is the same line for text that is already
  // in memory (a cloud pull, a history version, a dropped file read in the
  // browser), which the callers below must not apply when it is over. Returns
  // the size to hand enterTier, or null when the text was refused and the
  // open document stays.
  const admitUnderCap = useCallback(
    (md: string, name: string, size: number | undefined, verb: RefusalVerb): number | null => {
      const bytes = size ?? measureBytes(md);
      if (tierForSize(bytes) !== "tooLarge") return bytes;
      setRefusedDoc({ name, size: bytes, verb });
      return null;
    },
    []
  );

  // Every text that lands in the buffer passes through here, whichever way it
  // arrived (a file main read, a history version, a recovered draft, a cloud
  // pull, an edit the disk watcher handed over), and its size settles the tier
  // (src/lib/doc-tiers.ts). Main sends the size of a file it read; text that
  // was already in memory is measured, so a snapshot of a large document is
  // still a large document. A large one opens in Source view and stays there:
  // no rich pane, so no probe, no warm-up and no journal, and no live session
  // (see refreshCollab). The mode it displaced comes back with the next
  // ordinary document. A buffer over the cap (only an edit or a conversion
  // can get one there; a file that size is refused unread) is a large one
  // whose strip says what that means. Returns whether the document is large.
  const enterTier = useCallback(
    (md: string, path: string | null, size?: number): boolean => {
      const bytes = size ?? measureBytes(md);
      const tier = tierForSize(bytes);
      tierRef.current = tier;
      const large = tier !== "ok";
      largeDocRef.current = large;
      if (large) {
        setLargeDocSize(bytes);
        if (modeRef.current !== "edit") modeBeforeLargeRef.current = modeRef.current;
        setMode("edit");
        skipRichSafety(path);
      } else {
        setLargeDocSize(null);
        if (modeBeforeLargeRef.current !== null) {
          setMode(modeBeforeLargeRef.current);
          modeBeforeLargeRef.current = null;
        }
        // A CSV has no rich pane to prove anything about.
        if (isCsvName(path)) skipRichSafety(path);
        else assessRichSafety(md, path);
      }
      return large;
    },
    [assessRichSafety, skipRichSafety]
  );

  // The live session depends on the tier, so a document that changed tier in
  // place (grew past the line on disk, or shrank back) re-resolves it.
  const largeTier = largeDocSize !== null;
  useEffect(() => {
    refreshCollabRef.current();
  }, [largeTier]);

  // Edits can carry a document across either line in either direction: a
  // paste that takes a source document past the large line must not leave
  // Rich on offer (that is the freeze the tier exists to prevent), a large
  // document trimmed below it gets Rich back, and one edited past the cap
  // keeps its buffer and its saves while the strip says what that means
  // (largeDocumentNote). Measured a beat after typing stops, and only when
  // the character count cannot settle it: UTF-8 spends one to three bytes
  // per character, so a document under a third of a line in characters is
  // under it in bytes, and one past a line in characters is past it in
  // bytes. Nearly every keystroke in nearly every document exits here
  // without touching the text.
  useEffect(() => {
    if (!booted) return;
    const timer = setTimeout(() => {
      // A document that has just been loaded settles tierRef at once, but
      // this timer is only re-armed when React renders it. Coming due in
      // between, it would measure the last document against the new one's
      // tier and put a large document's Source-only state over an ordinary
      // one, with the mode it displaced already given back and gone. The
      // text is stale; the timer armed by the coming render has the real one.
      if (latestContent() !== content) return;
      const chars = content.length;
      const tier = tierRef.current;
      const settledByLength =
        tier === "ok"
          ? chars * 3 < LARGE_DOC_BYTES
          : tier === "large"
            ? chars >= LARGE_DOC_BYTES && chars * 3 < MAX_DOC_BYTES
            : chars >= MAX_DOC_BYTES;
      if (settledByLength) return;
      const bytes = measureBytes(content);
      if (tierForSize(bytes) !== tierRef.current) enterTier(content, filePath, bytes);
    }, EDIT_TIER_DELAY_MS);
    return () => clearTimeout(timer);
  }, [content, filePath, booted, enterTier, latestContent]);

  // The clean case: nothing local is at risk, so this finishes in one click.
  const handlePullUpdate = useCallback(async () => {
    const api = getElectronAPI();
    if (!api?.docResolve || !filePath) return;
    setUpdateBusy(true);
    setUpdateError(null);
    try {
      const res = await api.docResolve({ path: filePath, strategy: "cloud" });
      if (res.error) {
        setUpdateError(res.error);
        return;
      }
      if (typeof res.content === "string") {
        // What came back is what is now on disk.
        // Main refuses a cloud copy over the cap before writing it; this is
        // the same line for a copy that somehow reached here, and it leaves
        // the update on offer rather than pretending it was taken.
        const bytes = admitUnderCap(res.content, fileName ?? "This document", undefined, "reloaded");
        if (bytes === null) return;
        applyExternalDoc(res.content);
        enterTier(res.content, docRef.current.filePath, bytes);
      }
      setUpdateWaiting(null);
      setLibRefreshKey((k) => k + 1);
    } catch {
      setUpdateError("Couldn't reach the server.");
    } finally {
      setUpdateBusy(false);
    }
  }, [filePath, fileName, admitUnderCap, enterTier, applyExternalDoc]);

  // Whatever the dialog did, the file on disk now holds this content.
  const handleConflictResolved = useCallback(
    (next: string) => {
      const bytes = admitUnderCap(next, fileName ?? "This document", undefined, "reloaded");
      if (bytes !== null) {
        applyExternalDoc(next);
        enterTier(next, docRef.current.filePath, bytes);
      }
      setUpdateWaiting(null);
      setUpdateError(null);
    },
    [fileName, admitUnderCap, enterTier, applyExternalDoc]
  );

  // A document that is being swapped out must not leave its access behind for
  // the next one to inherit; refreshCollab re-resolves it against the server.
  // Docs with no cloud copy stay "local" so opening a plain file never flashes
  // an access banner at someone nobody has shared anything with.
  const resetDocAccess = useCallback(() => {
    setRoleState((prev) => (prev === "local" ? "local" : "checking"));
    setSharedBy(null);
    // Tear the live session down in the same tick the document changes. The
    // RichView key only covers collab-to-collab moves, so a config left
    // standing kept file A's room mounted under file B: B's content never
    // reached the editor, A's markdown kept arriving through onChange, and the
    // next save wrote A into B's path.
    setCollabCfg(null);
    setEnforcedLook(null);
    setPeers([]);
    // The conflict dialog is about one document's divergence from its cloud
    // copy. Left standing across a swap it described the previous file — and
    // its own state was frozen on the file it opened with, so the key on
    // <ConflictDialog> remounts it per document as well.
    setShowConflict(false);
    setUpdateError(null);
  }, []);

  // Just open. ShareGate resolves the prerequisites and offers the action that
  // clears each one, so a click can no longer resolve into a different surface
  // (Settings, the Library) or into nothing at all.
  const handleShareClick = useCallback(() => {
    setShowShare(true);
  }, []);

  // Open the share dialog to manage people on a doc I own (Cloud, "Shared by me").
  const handleManageShare = useCallback((docId: string, name: string) => {
    setManageShare({ docId, name });
  }, []);

  // Left rail: select a side-panel view. Clicking the active view closes it.
  // The panel a click on the pencil comes back to, so clicking it twice is not
  // a dead end.
  const lastPanelRef = useRef<LeftView>("library");
  const selectView = useCallback((v: LeftView) => {
    setShowLibrary((open) => {
      const next = selectLeftView(
        { view: leftViewRef.current, panelOpen: open, richVisible: true, canEdit: true },
        v,
        lastPanelRef.current
      );
      // Only a panel view can be "the panel you were on"; the pencil and the
      // full-width views have none to come back to.
      if (isPanelView(next.view)) lastPanelRef.current = next.view;
      setLeftView(next.view);
      return next.panelOpen;
    });
  }, []);

  // Close transient overlays (modals, palette) when a new document lands.
  // The docked side panel is persistent navigation chrome, not an overlay:
  // it stays open so browsing file-to-file doesn't slam it shut.
  const dismissDocumentUI = useCallback(() => {
    // A Markdown document landed, so its pane is the one to show.
    leaveLiveDocs();
    // The next document gets its own attempt at a live session.
    liveUnavailableRef.current = false;
    setLiveUnavailable(false);
    setShowStats(false);
    setShowPalette(false);
    setShowSearch(false);
    setShowHelp(false);
    setShowTheme(false);
    setShowSettings(false);
    setShowShare(false);
    setManageShare(null);
    if (!agentSecretShownRef.current) setShowAgents(false);
    setForkError(null);
  }, [leaveLiveDocs]);

  // Start a fresh, unsaved markdown doc.
  const handleNewFile = useCallback(async () => {
    if (document.querySelector(".markie-shell[inert], [role=dialog][aria-modal=true]")) return;
    if (documentsOpenRef.current) return;
    await settleDocument();
    dismissDocumentUI();
    resetDocAccess();
    resetDoc();
    setCanShare(false);
    enterTier("", null, 0);
  }, [dismissDocumentUI, resetDocAccess, enterTier, resetDoc, settleDocument]);

  // "New" asks what kind of document to start when the document workspace is
  // available, instead of silently assuming Markdown (or Word, from inside
  // the workspace). Without it, New keeps its original blank-Markdown meaning.
  const requestNewFile = useCallback(async () => {
    if (!documentsEnabled) { await handleNewFile(); return; }
    if (document.querySelector(".markie-shell[inert], [aria-modal=true]")) return;
    const shell = documentShellRef.current;
    if (documentsOpenRef.current && (!shell?.ready || shell.private || shell.busy || shell.commands?.modalOpen)) return;
    setShowNewDocument(true);
  }, [documentsEnabled, handleNewFile]);

  const handlePeersChange = useCallback((p: PeerUser[]) => setPeers(p), []);
  const handleCollabStatus = useCallback(
    (s: "connecting" | "connected" | "disconnected" | "unavailable" | "empty") => {
      if (s !== "unavailable" && s !== "empty") {
        setLiveStatus(s);
        return;
      }
      // Either way this document is read from the file until the next one
      // opens. "empty" is a viewer in a room no editor has written yet: the
      // synced copy is the document, so it shows without a note. The role
      // still locks the pane, and the view-only banner still says whose it is.
      liveUnavailableRef.current = true;
      if (s === "unavailable") setLiveUnavailable(true);
      setLiveStatus("disconnected");
      setCollabCfg(null);
    },
    []
  );

  const loadFile = useCallback(
    async (
      data:
        | { name: string; content: string; path: string | null; unsaved?: boolean; size?: number; large?: boolean }
        | TooLargePayload
    ) => {
      if (!await leaveDocuments()) return false;
      // Main refused the file for its size before reading it. Nothing about
      // the open document changes; the strip says what happened.
      if (isTooLarge(data)) {
        setRefusedDoc({ name: data.name, size: data.size });
        return false;
      }
      // A restore (history, a recovered draft) or a file read outside main
      // carries no size; it is measured here and refused over the cap.
      const bytes = admitUnderCap(data.content, data.name, data.size, data.unsaved ? "restored" : "opened");
      if (bytes === null) return false;
      setRefusedDoc(null);
      // Whatever the last document still owes disk lands before this one
      // replaces it. This is the P0: Markie used to drop it silently.
      await settleDocument();
      dismissDocumentUI();
      // Re-opening the document that is already open (Library click, a reveal,
      // a re-track) is not a document swap. Tearing the session down here left
      // it down: refreshCollab is keyed on filePath, so an unchanged path never
      // re-resolved the role and the live session never came back.
      if (!data.path || data.path !== docRef.current.filePath) resetDocAccess();
      const md = data.content;
      // A snapshot revert arrives with unsaved:true: the buffer holds the old
      // version while the file on disk still holds the new one, so the document
      // must show as dirty until the user saves (or discards) the revert.
      loadDoc({ name: data.name, content: md, path: data.path, unsaved: data.unsaved });
      // Main sends the size of a file it read; a restore of text already in
      // memory is measured (enterTier). The cap was checked on the file above.
      const large = enterTier(md, data.path, bytes);
      // A large document was registered by main when it read it, so its text
      // is not sent back to be hashed. Anything else is registered here,
      // including a converted buffer that measured large: main read an
      // ordinary file and did not register it.
      if (data.path && !data.large && !large) {
        getElectronAPI()?.registryTrack?.({
          path: data.path,
          name: data.name,
          content: data.content,
        });
      }
      setLibRefreshKey((k) => k + 1);
      return true;
    },
    [dismissDocumentUI, resetDocAccess, admitUnderCap, enterTier, loadDoc, settleDocument, leaveDocuments]
  );

  const openPath = useCallback(
    (p: string) => {
      if (documentsOpenRef.current && sameDocumentPath(p, docRef.current.filePath, getElectronAPI()?.platform)) { void leaveDocuments(); return; }
      getElectronAPI()
        ?.openFilePath(p)
        .then((file) => {
          if (file) loadFile(file);
        });
    },
    [loadFile, leaveDocuments]
  );

  // Files dropped onto the Library: register each on this device, open the last.
  const addingPaths = useRef(false);
  const [addingFiles, setAddingFiles] = useState(false);
  const addPaths = useCallback(
    async (paths: string[]) => {
      const api = getElectronAPI();
      if (!api || paths.length === 0) return;
      if (document.querySelector(".markie-shell[inert], [role=dialog][aria-modal=true]")) return;
      if (addingPaths.current || documentShellRef.current?.busy) {
        setForkError("Those files were not opened while another operation was running. Drop them again when the editor is ready."); return;
      }
      addingPaths.current = true;
      setAddingFiles(true);
      let lastText: FilePayload | null = null;
      try {
        if (documentsEnabled && documentShellRef.current && !await documentShellRef.current.prepareLeave()) return;
        for (const p of paths) {
          const file = await api.openFilePath(p);
          if (isTooLarge(file)) { setRefusedDoc({ name: file.name, size: file.size }); continue; }
          if (lastText && !lastText.large) {
            await api.registryTrack?.({ path: lastText.path, name: lastText.name, content: lastText.content });
          }
          if (file) lastText = file;
          else if (documentsEnabled && documentShellRef.current?.settleIncomingDocuments) {
            if (!await documentShellRef.current.settleIncomingDocuments()) {
              setForkError("Finish the pending document operation before opening the remaining dropped files."); return;
            }
            lastText = null;
          }
        }
        if (lastText) await loadFile(lastText);
        setLibRefreshKey((k) => k + 1);
      } catch { setForkError("The dropped files could not all be opened. Your current document was kept."); }
      finally { addingPaths.current = false; setAddingFiles(false); }
    },
    [loadFile, documentsEnabled]
  );

  const handleOpenFile = useCallback(() => {
    if (document.querySelector(".markie-shell[inert], [role=dialog][aria-modal=true]")) return;
    const api = getElectronAPI();
    if (api) {
      // Start the picker beside the document already open.
      api.openFile({ near: docRef.current.filePath }).then((result) => {
        if (result) loadFile(result);
      });
      return;
    }

    if (documentsEnabled) {
      const shell = documentShellRef.current;
      if (!shell?.ready) { setForkError("Document tools are still loading. Try Open again in a moment."); return; }
      shell.importFile();
      documentsOpenRef.current = true; setDocumentsOpen(true);
      return;
    }

    const input = document.createElement("input");
    input.type = "file";
    input.accept = ".md,.markdown,.mdx,.txt,.text,.log,.csv";
    input.onchange = async (e) => {
      const file = (e.target as HTMLInputElement).files?.[0];
      if (!file) return;
      const text = await file.text();
      loadFile({ name: file.name, content: text, path: null });
    };
    input.click();
  }, [loadFile, documentsEnabled]);

  // Imported here rather than at the top of the file because unified, remark,
  // rehype-katex, KaTeX and highlight.js are the heaviest thing the renderer
  // can pull in and nothing but export, print and PDF wants them. Loading them
  // when one of those runs keeps them off every launch. The chunk is cached
  // after the first export, so the second one does not wait again.
  const getPreviewHTML = useCallback(
    async (md?: string): Promise<string> => {
      const { renderMarkdownHTML } = await import("@/lib/markdown-html");
      return renderMarkdownHTML(md ?? content);
    },
    [content]
  );

  // While a rich session is live, the desktop writes its own file from the
  // room's serialization. That is only safe when the room writes this file
  // back byte for byte (roomCarries, src/lib/live-snapshot-rich.ts): front
  // matter and the constructs the solo editor holds aside are the known
  // losses and answer at once; anything else the serializer cannot
  // reproduce is found by writing the file through a room once, as the
  // session starts. For a file the room cannot carry, the room's text must
  // never reach the buffer: autosave wrote it over the file as soon as this
  // desktop seeded the room, before a key was pressed. Edits still reach the
  // room and every peer, and the file keeps its bytes: the same rule the web
  // app and the phone apply to the stored cloud copy.
  //
  // Until the check answers, the room's text waits beside the buffer
  // (liveTextRef) rather than in it; "not proved yet" counts as not safe.
  const liveRich = !!collabCfg && !plainText;
  const [liveCarry, setLiveCarry] = useState<{ docId: string; carries: boolean } | null>(null);
  const liveStartTextRef = useRef<string | null>(null);
  useEffect(() => {
    if (!liveRich || !collabCfg) {
      liveStartTextRef.current = null;
      setLiveCarry(null);
      return;
    }
    const docId = collabCfg.docId;
    const text = latestContent();
    liveStartTextRef.current = text;
    let cancelled = false;
    void import("@/lib/live-snapshot-rich").then(({ roomCarries }) => {
      if (cancelled) return;
      setLiveCarry({ docId, carries: roomCarries(text) });
    });
    return () => { cancelled = true; };
    // Once per session: what the file said as the session started.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [liveRich, collabCfg?.docId]);
  const liveCarryKnown = !!collabCfg && liveCarry?.docId === collabCfg.docId;
  const liveRichRefused = useMemo(
    () =>
      liveRich &&
      (richRoomCannotCarry(doc.savedContent) ||
        richRoomCannotCarry(content) ||
        (liveCarryKnown && liveCarry?.carries === false)),
    [liveRich, doc.savedContent, content, liveCarryKnown, liveCarry]
  );
  // The check has not answered yet: nothing from the room is written.
  const liveRichPending = liveRich && !liveRichRefused && !liveCarryKnown;
  const liveRichHeld = liveRichRefused || liveRichPending;
  // The room's latest text as this desktop's pane wrote it, kept whether or
  // not it reaches the buffer: Copy all, Save a Copy and export read it while
  // the file is not being written.
  const liveTextRef = useRef<string | null>(null);
  useEffect(() => {
    if (!collabCfg) liveTextRef.current = null;
  }, [collabCfg]);

  // The document as it stands *now*. The rich pane serializes on a 250 ms
  // debounce, so exporting or saving straight after a keystroke used to use the
  // previous version of the text; flushing returns the current one and pushes
  // it into state on the way past.
  // Nothing pending in the rich pane means the buffer is already current, but
  // "current" has to mean the last write, not the last render: an autosave
  // fires from a timer and can beat React to it.
  // A refused live room is never read back (see liveRichRefused), so the
  // buffer stays the file and every write to the file that starts here
  // (save, autosave, drafts) stays byte-faithful to it.
  const currentMarkdown = useCallback(
    (): string => plainText || liveRichHeld
      ? latestContent()
      : flushRichRef.current?.() ?? latestContent(),
    [latestContent, plainText, liveRichHeld]
  );

  // What the reader sees: while a live room is not being written to the
  // file, the room's text, not the file's. Copy all, Save a Copy and every
  // export take this, and say which text they took; handing out the file
  // without the edits on screen, and without a word, was the bug.
  const liveRichRefusedRef = useRef(liveRichRefused);
  liveRichRefusedRef.current = liveRichRefused;
  const outputMarkdown = useCallback(
    (action?: LiveOutputAction): string => {
      if (plainText || !liveRichHeld) return currentMarkdown();
      const live = flushRichRef.current?.() ?? liveTextRef.current ?? latestContent();
      if (action && liveRichRefusedRef.current) setForkError(liveOutputNote(action));
      return live;
    },
    [plainText, liveRichHeld, currentMarkdown, latestContent]
  );
  const exportMarkdown = useCallback(() => outputMarkdown("exported"), [outputMarkdown]);
  const copyMarkdown = useCallback(() => outputMarkdown("copied"), [outputMarkdown]);

  // Paper, PDF, and standalone HTML all render through main's one hidden
  // window, so they share one in-flight guard and one error surface.
  const { exporting, exportPDF, exportHTML, exportAs, printDocument } = useDocumentExport({
    previewHTML: getPreviewHTML,
    currentMarkdown: exportMarkdown,
    docPath: () => docRef.current.filePath,
    fileName,
    plainText,
    onError: setForkError,
  });

  const handleSaveAs = useCallback(async (defaultName?: string): Promise<SaveResult | null> => {
    const api = getSafeAPI();
    if (!api) return null;
    const name = defaultName ?? fileName ?? "untitled.md";
    // A copy holds what is on screen: in a live session whose room is not
    // written to the file, that is the room's text, and the buffer takes it
    // too once the copy is the open document (below).
    const liveCopy = liveRichRefusedRef.current;
    const md = liveCopy ? outputMarkdown() : currentMarkdown();
    // The extension the user types in the dialog is the one that decides the
    // format, and they only type it after the content has been encoded. Hand
    // main both encodings so it can write the right one once, instead of the
    // renderer writing the file a second time behind the save sheet.
    // An open CSV is already CSV: saved under a .csv name it is written as it
    // is, and under any other name as the Markdown table of the same rows. A
    // Markdown document saved as .csv keeps its first table.
    const fromCsv = isCSVName(fileName);
    const csvContent = fromCsv ? md : markdownTableToCSV(md);
    const otherContent = fromCsv ? csvToMarkdownTable(md) : md;
    const res = await api.saveFileAs({
      defaultName: name,
      content: otherContent,
      csvContent,
    });
    if (res?.error) return res;
    if (res.success && res.path && res.name) {
      // Which bytes actually landed. An older main has no `wroteCsv` and wrote
      // `content` verbatim, so a .csv still needs the one re-encode + rewrite.
      let written = res.wroteCsv === undefined ? otherContent : res.wroteCsv ? csvContent : otherContent;
      if (res.wroteCsv === undefined && isCSVName(res.name)) {
        written = csvContent;
        const rewrite = await api.saveFile({ filePath: res.path, content: written });
        if (rewrite?.error || rewrite?.success === false) {
          return {
            success: false,
            path: res.path,
            name: res.name,
            error:
              rewrite?.error ??
              `Saved, but couldn't rewrite ${res.name} in that format.`,
          };
        }
      }
      // CSV keeps the first table and nothing else. Saying so after the fact is
      // the least we owe someone who just watched their prose disappear.
      const dropped = !fromCsv && isCSVName(res.name) ? csvDropsContent(md) : null;
      setForkError(
        dropped?.drops
          ? dropped.hasTable
            ? `Saved as CSV: ${dropped.droppedLines} line${dropped.droppedLines === 1 ? "" : "s"} outside the first table are not in that file.`
            : "Saved as CSV: this document has no table, so the file is empty."
          : liveCopy
            ? liveOutputNote("saved")
            : null
      );
      // A different file is open now, so whatever access the last one carried
      // stops applying here.
      resetDocAccess();
      setLocation(res.path, res.name);
      // The buffer held the original file, not the live text the copy took.
      // Nor is it what a save into the other format wrote: the open document
      // is now that file, so it holds that file's text.
      if (liveCopy || written !== md) applyExternalDoc(written);
      else markSaved(md);
      // Save As commits the untitled buffer, so its journal entry is spent too.
      void getElectronAPI()?.draftSave?.({ path: null, name: null, content: "" });
      // A file Markie wrote and now has open belongs in the registry like any
      // file it opens. A fresh row is local-only with no cloud doc, which is
      // exactly what a copy has to stay.
      await api.registryTrack?.({
        path: res.path,
        name: res.name,
        content: written,
      });
      setLibRefreshKey((k) => k + 1);
    }
    return res;
  }, [fileName, currentMarkdown, outputMarkdown, resetDocAccess, markSaved, applyExternalDoc, setLocation]);

  // Resolves to an error message when the save landed on disk but not in the
  // cloud, and to null otherwise.
  const handleSave = useCallback(async (
    // force: the user has already resolved a disk conflict in the app, so main
    // does not put the same question a second time in a native dialog.
    // autosave: nobody asked for this write, so it must never raise a dialog
    // and must refuse rather than overwrite a file that moved underneath it.
    { force = false, autosave = false }: { force?: boolean; autosave?: boolean } = {}
  ): Promise<string | null> => {
    const api = getSafeAPI();
    if (!api) return null;
    // A manual save is the flush. Cancelling first means the pending timer
    // cannot fire straight after it and write the same bytes twice.
    if (!autosave) saveGuardRef.current.cancel();
    if (!filePath) {
      const saved = await handleSaveAs();
      return saved?.error ?? null;
    }
    const md = currentMarkdown();
    const res = await api.saveFile({ filePath, content: md, force, autosave });
    // Every caller of handleSave discards the return value, so a save that
    // never reached disk has to say so here or it says nothing at all.
    if (res?.error) {
      setForkError(res.error);
      return res.error;
    }
    // The file changed underneath us and the user chose to take the disk copy
    // rather than overwrite it. Load it in place of what they had.
    if (res.code === "reloaded" && typeof res.content === "string") {
      const bytes = admitUnderCap(res.content, fileName ?? "This document", res.size, "reloaded");
      if (bytes !== null) {
        applyExternalDoc(res.content);
        enterTier(res.content, filePath, bytes);
      }
      return null;
    }
    // An autosave found the same collision. Nothing was written and nobody was
    // interrupted: raise the strip the user already knows, and let the gate
    // below hold autosave off until they resolve it.
    if (res.code === "disk-changed" && typeof res.content === "string") {
      setDiskChange({ content: res.content, size: res.size });
      return DISK_CHANGED;
    }
    if (res.success) {
      markSaved(md);
      // These bytes are on disk now, so the journal entry for them is spent.
      void getElectronAPI()?.draftSave?.({ path: filePath, name: fileName, content: "" });
      // ⌘S in a live session whose room is not written to this file saved
      // the file as it was, without the edits on screen. Say so, every time
      // it is asked for: a silent save reads as "saved".
      if (!autosave && liveRichRefusedRef.current) setForkError(LIVE_FILE_REFUSAL_NOTE);
      // Push the snapshot if this file is cloud-synced — except during a live
      // session, where peers saving would race the version counter into fake
      // conflicts; the Yjs update log is the source of truth while live.
      if (!collabCfg) {
        const push = await api.docPush?.({
          path: filePath,
          name: fileName ?? "untitled.md",
          content: md,
        });
        // The file is on disk but not in the cloud. The Library shows the row
        // as "Not backed up", but nobody reads a return value: every caller of
        // handleSave discards it, so this used to be a backup that silently
        // never happened. Say it on the banner as well.
        // TODO(toast): move this to a toast once the toast system lands.
        if (push?.error) {
          setForkError(push.error);
          return push.error;
        }
        // A push refused for a stale version means the strip's answer is out
        // of date: the row is "conflict" now, and a strip drawn a moment ago
        // still offers a one-click Update. Ask again so it offers a review.
        if (push?.conflict) checkUpdates();
      }
    }
    return null;
  }, [filePath, fileName, currentMarkdown, handleSaveAs, collabCfg, admitUnderCap, enterTier, applyExternalDoc, markSaved, checkUpdates]);

  // Autosave arms only where a write is provably safe: a real file to write,
  // the right to write it, no unresolved disk conflict, and either Source
  // (CodeMirror is byte-faithful) or a rich pipeline that has proved it can
  // reconstruct this document. "Not proved yet" counts as not safe.
  const autosaveEligible =
    filePath !== null &&
    docEditable &&
    diskChange === null &&
    !showDiskConflict &&
    (mode === "edit" || richArmed);
  const saveGuard = useSaveGuard({
    save: async () => (await handleSave({ autosave: true })) === null,
    eligible: autosaveEligible,
    docKey: filePath,
    document: { path: filePath, name: fileName, content, dirty: isDirty },
    booted,
    journal: largeDocSize === null,
  });
  useEffect(() => {
    saveGuardRef.current = saveGuard;
  }, [saveGuard]);

  const openDocumentsWorkspace = useCallback(async (canActivate?: () => boolean) => {
    if (canActivate && !canActivate()) return false;
    if (documentsEnabled && documentsOpenRef.current) { leaveLiveDocs(); return true; }
    currentMarkdown();
    await settleDocument();
    if (canActivate && !canActivate()) return false;
    const md = currentMarkdown();
    const previousPath = docRef.current.filePath;
    if (md !== docRef.current.savedContent) {
      const api = getElectronAPI();
      if (!api?.draftSave && !documentsEnabled) {
        setForkError("Save or copy your Markdown changes before opening Documents.");
        return false;
      }
      try {
        if (api?.draftSave) {
          const saved = await api.draftSave({ path: previousPath, name: docRef.current.fileName, content: md });
          if (!saved?.ok) throw new Error("Recovery was not saved.");
        }
      } catch {
        setForkError("Your Markdown recovery copy could not be saved. Keep this window open and save the file first.");
        return false;
      }
    }
    if (previousPath !== docRef.current.filePath || md !== currentMarkdown()) {
      setForkError("New Markdown edits arrived while saving recovery. Open Documents again when you are ready.");
      return false;
    }
    if (canActivate && !canActivate()) return false;
    if (documentsEnabled) { documentsOpenRef.current = true; setDocumentsOpen(true); setShowFind(false); leaveLiveDocs(); }
    return true;
  }, [currentMarkdown, settleDocument, documentsEnabled, leaveLiveDocs]);
  useEffect(() => {
    if (!booted || (!plainText && mode !== "edit" && largeDocSize === null && !richEditor)
      || nativeDocumentRequest === handledNativeRequest.current) return;
    handledNativeRequest.current = nativeDocumentRequest;
    void openDocumentsWorkspace();
  }, [booted, plainText, mode, largeDocSize, richEditor, nativeDocumentRequest, openDocumentsWorkspace]);
  const prepareMarkdownClose = useCallback(async () => {
    currentMarkdown();
    await settleDocument();
    const snapshot = { path: docRef.current.filePath, name: docRef.current.fileName, content: currentMarkdown() };
    if (snapshot.content === docRef.current.savedContent) return true;
    try {
      const saved = await getElectronAPI()?.draftSave?.(snapshot);
      if (!saved?.ok) throw new Error("Recovery was not saved.");
      if (snapshot.path !== docRef.current.filePath || snapshot.content !== currentMarkdown()) throw new Error("Newer edits arrived.");
      return true;
    } catch {
      setForkError("Window kept open. Your Markdown recovery could not be confirmed. Save or export it before closing.");
      return false;
    }
  }, [currentMarkdown, settleDocument]);
  const createDocument = useCallback(async (format: EditableDocumentFormat) => {
    if (format === "markdown") { if (await leaveDocuments()) await handleNewFile(); return; }
    if (!documentShellRef.current?.ready) { setForkError("Document tools are still loading. Try again in a moment."); return; }
    if (await openDocumentsWorkspace()) documentShellRef.current?.create(format);
  }, [openDocumentsWorkspace, leaveDocuments, handleNewFile]);
  const openDocument = useCallback(async (record: LibraryRecord) => {
    if (await openDocumentsWorkspace()) documentShellRef.current?.open(record);
  }, [openDocumentsWorkspace]);
  const openCloudDocument = useCallback(async (id: string) => {
    if (!documentsEnabled || cloudHandoffRef.current || document.querySelector(".markie-shell[inert], [role=dialog][aria-modal=true]")) return;
    const shell = documentShellRef.current;
    if (!shell?.ready || shell.busy || shell.private || !shell.openCloudDocument) return;
    setForkError((error) => error === CLOUD_HANDOFF_ERROR ? null : error);
    const markdown = currentMarkdown();
    const intent: CloudHandoff = { id, source: { selectedId: shell.selectedId, name: shell.name, hasSession: shell.hasSession }, accountId: account?.id ?? null,
      markdown: { path: docRef.current.filePath, name: docRef.current.fileName, content: markdown }, prepared: false };
    cloudHandoffRef.current = intent;
    setCloudHandoff(intent);
    let preparedIntent = false;
    try {
      if (!await shell.prepareLeave() || cloudHandoffRef.current !== intent) return;
      if (!await openDocumentsWorkspace(() => cloudHandoffRef.current === intent) || cloudHandoffRef.current !== intent) return;
      const prepared = { ...intent, prepared: true };
      preparedIntent = true;
      cloudHandoffRef.current = prepared;
      setCloudHandoff(prepared);
    } catch { if (cloudHandoffRef.current === intent) setForkError(CLOUD_HANDOFF_ERROR); }
    finally {
      if (cloudHandoffRef.current === intent) {
        cloudHandoffRef.current = null;
        setCloudHandoff(null);
        // The error and any refusal UI live with the retained document. A
        // full-page Cloud must step aside when preparation abandons the
        // handoff, or both would sit hidden behind it.
        if (!preparedIntent && showLibrary && leftView === "cloud") setShowLibrary(false);
      }
    }
  }, [documentsEnabled, openDocumentsWorkspace, currentMarkdown, account?.id, showLibrary, leftView]);
  useEffect(() => {
    if (!cloudHandoff || cloudHandoffRef.current !== cloudHandoff) return;
    const shell = documentShellRef.current;
    const cancel = () => { cloudHandoffRef.current = null; setCloudHandoff(null); };
    if (!documentsEnabled || closingWindow || showSettings || showTheme || showPalette || showSearch || showHelp || showShare || signInReason || showAgents || manageShare
      || document.querySelector(".markie-shell[inert], [role=dialog][aria-modal=true]") || !shell || shell.private || shell.commands?.modalOpen
      || shell.selectedId !== cloudHandoff.source.selectedId || shell.name !== cloudHandoff.source.name || shell.hasSession !== cloudHandoff.source.hasSession
      || (account?.id ?? null) !== cloudHandoff.accountId || filePath !== cloudHandoff.markdown.path || fileName !== cloudHandoff.markdown.name
      || currentMarkdown() !== cloudHandoff.markdown.content) { cancel(); return; }
    if (!cloudHandoff.prepared) return;
    if (!documentsOpen || !documentsOpenRef.current) { cancel(); return; }
    // A full-page Cloud stays in place while preparation can still refuse,
    // so a failed handoff leaves the row available for a safe retry. Only a
    // prepared intent earns the workspace switch.
    if (showLibrary && leftView === "cloud") { setShowLibrary(false); return; }
    // Eager refs and one animation frame do not prove the Host's active/busy
    // React commit has landed. Retain this intent until its shell publishes it.
    if (!shell.ready || shell.busy || document.querySelector(".docs-embedded-host")?.closest("[inert]")) return;
    cancel();
    shell.openCloudDocument?.(cloudHandoff.id);
  }, [cloudHandoff, documentsOpen, documentShell, documentsEnabled, closingWindow, showSettings, showTheme, showPalette, showSearch, showHelp, showShare, signInReason, showAgents, manageShare, account?.id, filePath, fileName, content, currentMarkdown, showLibrary, leftView]);
  const openVault = useCallback(async () => {
    if (await openDocumentsWorkspace()) documentShellRef.current?.showVault();
  }, [openDocumentsWorkspace]);
  const openLiveDocsPreview = useCallback(async () => {
    const api = getElectronAPI()?.liveDocsPreview;
    if (!api) return;
    const choice = await api.choose();
    if (!choice.ok && choice.code === "canceled") return;
    setLiveDocsChoice((prev) => ({ id: (prev?.id ?? 0) + 1, choice }));
  }, []);
  // Make interactive (Live Docs, super-nightly): the open Markdown becomes a
  // new, unsaved .wd in the document workspace, which the user then saves
  // with Save As. The Markdown file is never written by this. It crosses
  // panes the way the cloud handoff does: take the text as it stands first,
  // let the Markdown pane settle and step aside, then hand the workspace a
  // draft it can refuse.
  const [makeInteractiveAvailable] = useState(() => documentsEnabled && nightlyFeaturesEnabled());
  const makingInteractive = useRef(false);
  const makeInteractive = useCallback(async () => {
    if (!makeInteractiveAvailable || makingInteractive.current || documentsOpenRef.current) return;
    if (document.querySelector(".markie-shell[inert], [role=dialog][aria-modal=true]")) return;
    const shell = documentShellRef.current;
    if (!shell?.ready || shell.private || !shell.createFrom) { setForkError("Document tools are still loading. Try again in a moment."); return; }
    const { filePath: origin, fileName: name } = docRef.current;
    if (isPlainTextName(name) || isCSVName(name)) return;
    const text = currentMarkdown();
    makingInteractive.current = true;
    try {
      if (!await openDocumentsWorkspace()) return;
      const draft = { name: interactiveCopyName(name), text, pictureOrigin: origin && isMarkdownName(origin) ? origin : null };
      if (!documentShellRef.current?.createFrom?.(draft)) setForkError("Markie could not open the interactive copy. Your Markdown file was not changed.");
    } finally { makingInteractive.current = false; }
  }, [makeInteractiveAvailable, currentMarkdown, openDocumentsWorkspace]);
  const runDocumentCommand = useCallback((command: string) => {
    if (!documentMenuCommands.some((item) => item.id === command) && !["find", "undo", "redo", "zoom-in", "zoom-out"].includes(command)) return;
    if (document.querySelector(".markie-shell[inert], [role=dialog][aria-modal=true]")) return;
    if (command === "new-markdown" || command === "new-word" || command === "new-text" || command === "new-darkmown") {
      void createDocument(command === "new-markdown" ? "markdown" : command === "new-word" ? "docx" : command === "new-darkmown" ? "darkmown" : "text"); return;
    }
    // New documents leave the Live Docs area; nothing else here has a
    // document in it to act on.
    if (liveDocsOpenRef.current) return;
    if (command === "make-interactive") { void makeInteractive(); return; }
    if (documentsOpenRef.current) {
      const shell = documentShellRef.current;
      if (shell?.private || shell?.busy || shell?.commands?.modalOpen || document.querySelector(".docs-embedded-host")?.closest("[inert]")) return;
      const target = shell?.commands;
      if (target?.enabledCommands.includes(command)) target.execute(command);
      return;
    }
    if (!docEditable || mode === "edit" || !richEditor || richEditor.isDestroyed || !richEditor.isEditable) return;
    const action = FORMAT_MENU_ACTIONS[command], style = FORMAT_MENU_STYLES[command];
    if (action) executeDocToolbarAction(richEditor, action);
    else if (style) setDocToolbarStyle(richEditor, style);
  }, [docEditable, mode, richEditor, createDocument, makeInteractive]);
  const nativeCommandHandler = useRef(runDocumentCommand);
  const scheduleDocumentCommand = useCallback((command: string) => {
    setShowPalette(false);
    requestAnimationFrame(() => nativeCommandHandler.current(command));
  }, []);
  useEffect(() => { nativeCommandHandler.current = runDocumentCommand; }, [runDocumentCommand]);
  useEffect(() => getElectronAPI()?.onDocumentCommand?.((command) => nativeCommandHandler.current(command)), []);
  const menuSignature = useRef("");
  useEffect(() => {
    const api = getElectronAPI();
    if (!api?.setDocumentMenuState) return;
    const paused = !booted || closingWindow || liveDocsOpen || showSettings || showTheme || showPalette || showSearch || showHelp || showShare || !!signInReason || showAgents || !!manageShare || documentsOpen && !!documentShell?.commands?.modalOpen;
    const renderer = paused ? "none" : documentsOpen ? documentShell?.renderer ?? "none" : "markdown";
    const capable = documentsOpen ? documentShell?.private || documentShell?.busy ? [] : documentShell?.commands?.enabledCommands ?? []
      : docEditable && mode !== "edit" && richEditor && !richEditor.isDestroyed && richEditor.isEditable ? [...Object.keys(FORMAT_MENU_ACTIONS), ...Object.keys(FORMAT_MENU_STYLES)] : [];
    const interactive = makeInteractiveAvailable && !documentsOpen && !!documentShell?.ready && !documentShell.private && !plainText && !isCSVName(fileName) ? ["make-interactive"] : [];
    const enabledCommands = paused || renderer === "none" ? [] : [...new Set([...(documentsEnabled ? ["new-markdown", ...(documentShell?.ready ? ["new-word", "new-text", "new-darkmown"] : [])] : []), ...interactive, ...capable])].filter((id) => documentMenuCommands.some((item) => item.id === id));
    const signature = JSON.stringify({ renderer, enabledCommands });
    if (signature === menuSignature.current) return;
    menuSignature.current = signature;
    void api.setDocumentMenuState({ renderer, enabledCommands }).then((result) => { if (!result.ok) menuSignature.current = ""; }).catch(() => { menuSignature.current = ""; });
  }, [booted, closingWindow, liveDocsOpen, showSettings, showTheme, showPalette, showSearch, showHelp, showShare, signInReason, showAgents, manageShare, documentsOpen, documentShell, docEditable, mode, richEditor, documentsEnabled, makeInteractiveAvailable, plainText, fileName]);

  // The one way a user edit reaches the buffer, and so the only thing that may
  // ever arm a write. Loads, pulls, and reloads go through the document hook's
  // other transitions and must never come through here.
  const editContent = useCallback(
    (md: EditInput) => {
      editDoc(md);
      saveGuard.noteEdit();
    },
    [editDoc, saveGuard]
  );
  // The rich pane's edits, unless they come out of a live room that cannot
  // carry this file, or one not yet proved to (see liveRichRefused). Either
  // way the room's text is kept beside the buffer for Copy all, Save a Copy
  // and export.
  const editRichContent = useCallback(
    (md: string) => {
      if (collabCfg) liveTextRef.current = md;
      if (!liveRichHeld) editContent(md);
    },
    [collabCfg, liveRichHeld, editContent]
  );
  // The check proved the room carries this file: what the room said while
  // it ran goes to the buffer now, as it would have then.
  const liveCarries = liveCarryKnown && liveCarry?.carries === true && !liveRichRefused;
  useEffect(() => {
    if (!liveCarries) return;
    const held = liveTextRef.current;
    if (held !== null && held !== latestContent()) editContent(held);
    // Once, as the answer lands.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [liveCarries]);

  // Resolves to an error message when the copy could not be made, null when it
  // was made or the user backed out of the dialog.
  const handleFork = useCallback(async (): Promise<string | null> => {
    const base = fileName ?? "untitled.md";
    const forkName = base.includes(".")
      ? base.replace(/(\.[^.]+)$/, " copy$1")
      : `${base} copy`;
    const res = await handleSaveAs(forkName);
    if (!res || res.canceled) return null;
    if (!res.success || !res.path) return res?.error ?? "Couldn't write the copy.";
    // A copy is how someone leaves a document they can only read, so it must not
    // be a second window onto that same document. Saving over a file that is
    // already cloud-linked keeps that file's link, so read the row back rather
    // than trusting the new name made it local.
    const row = await getElectronAPI()?.registryGet?.(res.path);
    if (row?.cloud_doc_id) {
      return "That copy is still linked to a synced document. Save it under a name that isn't already in your Library.";
    }
    return null;
  }, [fileName, handleSaveAs]);

  // Every route to "Make a copy" reports through the banner: the menu, the
  // command palette, and the banner's own button.
  const handleMakeCopy = useCallback(async () => {
    const err = await handleFork();
    // Only a failure overwrites the banner. A copy that worked may already have
    // put a "saved as CSV, here is what it dropped" warning there, and clearing
    // it unconditionally was how that warning went unread.
    if (err) setForkError(err);
  }, [handleFork]);

  // Named for the file manager the reader actually has, so the palette entry
  // matches the File menu and the word they would search for.
  const revealLabel = useMemo(() => {
    const platform = getElectronAPI()?.platform;
    if (platform === "win32") return "Show in Explorer";
    if (platform === "linux") return "Show in File Manager";
    return "Reveal in Finder";
  }, []);

  // Show the open document in Finder, so it can be dragged into another app.
  // A document that has never been saved has no file to point at, so save it
  // first rather than opening a window onto nowhere.
  const handleReveal = useCallback(async () => {
    const api = getElectronAPI();
    if (!api) return;
    const current = docRef.current.filePath;
    if (!current) {
      await handlersRef.current.saveAs();
      const saved = docRef.current.filePath;
      if (!saved) return;
      await api.revealFile?.(saved);
      return;
    }
    await api.revealFile?.(current);
  }, []);

  const handleRename = useCallback(async (newName: string) => {
    const api = getElectronAPI();
    if (!api || !filePath || !newName.trim()) return;
    const res = await api.renameFile({
      oldPath: filePath,
      newName: newName.trim(),
    });
    if (res.success && res.path && res.name) {
      setLocation(res.path, res.name);
      // The Library row is the file's name; it changed.
      setLibRefreshKey((k) => k + 1);
    }
  }, [filePath, setLocation]);

  // The web build has no main process to hold the window open, so the
  // browser's own prompt is the only net under an unsaved buffer.
  useEffect(() => {
    if (getElectronAPI()) return;
    const onBeforeUnload = (e: BeforeUnloadEvent) => {
      if (docRef.current.isDirty) e.preventDefault();
    };
    window.addEventListener("beforeunload", onBeforeUnload);
    return () => window.removeEventListener("beforeunload", onBeforeUnload);
  }, []);

  // Window title tracks the open file and dirty state
  useEffect(() => {
    const name = liveDocsOpen ? liveDocsShell?.activeName ?? liveDocsShell?.projectName ?? "Live Docs" : documentsOpen ? documentShell?.name : fileName;
    const dirty = liveDocsOpen ? liveDocsShell?.activeDirty : documentsOpen ? documentShell?.dirty : isDirty;
    document.title = name
      ? `${dirty ? "• " : ""}${name} — Markie`
      : "Markie";
  }, [fileName, isDirty, documentsOpen, documentShell?.name, documentShell?.dirty, liveDocsOpen, liveDocsShell?.activeName, liveDocsShell?.projectName, liveDocsShell?.activeDirty]);

  // Drag and drop
  useEffect(() => {
    const handleDragOver = (e: DragEvent) => {
      e.preventDefault();
      e.stopPropagation();
      setIsDragging(true);
    };

    const handleDragLeave = (e: DragEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.relatedTarget === null) {
        setIsDragging(false);
      }
    };

    const handleDrop = async (e: DragEvent) => {
      e.preventDefault();
      e.stopPropagation();
      setIsDragging(false);

      const file = e.dataTransfer?.files[0];
      if (!file) return;

      // In the desktop app, resolve the real on-disk path so the dropped file
      // tracks in the registry (and can be organized), instead of an untracked
      // in-memory copy. Falls back to the browser File API on the web.
      const api = getElectronAPI();
      const realPath = api?.pathForFile?.(file) ?? null;
      if (realPath) {
        openPath(realPath);
        return;
      }
      // A file Markie does not open as a document reaches here with no path,
      // because the grant refused it. Reading it anyway used to load a PNG's
      // bytes into the editor as text. Dropping one onto the document attaches
      // it instead (rich-view handles that and stops the event); dropping one
      // out here has nothing to attach it to.
      if (!opensAsDocument(file.name)) return;
      const text = await file.text();
      loadFile({ name: file.name, content: text, path: null });
    };

    window.addEventListener("dragover", handleDragOver);
    window.addEventListener("dragleave", handleDragLeave);
    window.addEventListener("drop", handleDrop);

    return () => {
      window.removeEventListener("dragover", handleDragOver);
      window.removeEventListener("dragleave", handleDragLeave);
      window.removeEventListener("drop", handleDrop);
    };
  }, [loadFile, openPath]);

  // Keyboard shortcuts
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      // Ctrl+` toggles the integrated terminal (Cmd+` is a macOS system key)
      if (TERMINAL_ENABLED && e.ctrlKey && e.key === "`") {
        e.preventDefault();
        setShowTerminal((v) => !v);
        return;
      }
      // ⇧⌘F searches every document, from any editor. Checked before the
      // find-bar branch below, which would otherwise read it as ⌘F.
      if ((e.metaKey || e.ctrlKey) && e.shiftKey && !e.altKey && e.code === "KeyF") {
        e.preventDefault();
        if (!document.querySelector(".markie-shell[inert], [role=dialog][aria-modal=true]")) setShowSearch(true);
        return;
      }
      // The shell owns New even while an embedded editor owns Save and Open.
      if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "n") {
        if (e.defaultPrevented || e.isComposing) return;
        e.preventDefault();
        if (!e.repeat) void requestNewFile();
        return;
      }
      // The Live Docs area takes Save for its open file. Every other key
      // below acts on a pane that is not on screen.
      if (liveDocsOpenRef.current) {
        if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "s") {
          e.preventDefault();
          liveDocsShellRef.current?.save();
          return;
        }
        if (!["k", "l", "/"].includes(e.key.toLowerCase())) return;
      }
      if (documentsOpenRef.current && !["k", "l", "/"].includes(e.key.toLowerCase())) return;
      if (e.metaKey || e.ctrlKey) {
        // Matched on e.code, not e.key: holding Option on macOS turns "f" into
        // "ƒ", so ⌥⌘F would never be recognised by name.
        //
        // ⌘F finds, ⌥⌘F finds and replaces. ⌘G steps, and opens the bar on the
        // last search when it is closed; the bar owns which match is current,
        // so it is the one that handles the step.
        if (e.code === "KeyF") {
          e.preventDefault();
          setFindWithReplace(e.altKey);
          setShowFind(true);
          return;
        }
        if (e.code === "KeyG") {
          e.preventDefault();
          setShowFind(true);
          return;
        }
        switch (e.key) {
          case "o":
            e.preventDefault();
            handleOpenFile();
            break;
          case "1":
            e.preventDefault();
            requestMode("preview");
            break;
          case "2":
            e.preventDefault();
            setMode("edit");
            break;
          case "3":
            e.preventDefault();
            requestMode("split");
            break;
          case "s":
            e.preventDefault();
            if (e.shiftKey) {
              handleSaveAs();
            } else {
              handleSave();
            }
            break;
          case "k":
            e.preventDefault();
            setShowPalette((v) => !v);
            break;
          case "l":
            e.preventDefault();
            selectView("library");
            break;
          case "/":
            e.preventDefault();
            setShowHelp((v) => !v);
            break;
        }
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [
    requestMode,
    handleOpenFile,
    handleSave,
    handleSaveAs,
    handleNewFile,
    requestNewFile,
    selectView,
  ]);

  // Latest handlers, readable from once-registered IPC listeners
  // ⌘Z has to reach whichever editor the caret is in. Each keeps its own
  // history and none can undo the others, so the target is decided from focus.
  const runUndoRedo = useCallback(
    (direction: "undo" | "redo") => {
      if (document.querySelector(".markie-shell[inert]")) return;
      const target = undoTargetFor(document.activeElement, {
        hasRich: !!richEditor,
        hasSource: !!sourceHandle,
      });
      if (target !== "native" && (!docEditable || document.querySelector('[role="dialog"][aria-modal="true"]'))) return;
      if (target === "rich" && richEditor && !richEditor.isDestroyed && richEditor.isEditable) {
        richEditor.chain().focus()[direction]().run();
      } else if (target === "source" && sourceHandle) {
        sourceHandle[direction]();
        sourceHandle.focus();
      } else if (target === "native") {
        // A plain field: let the platform do what it already does well.
        document.execCommand(direction);
      }
    },
    [richEditor, sourceHandle, docEditable]
  );

  // The IPC subscriptions below are installed once, so anything they compare
  // against has to be read through a ref rather than captured.
  const filePathRef = useRef<string | null>(null);
  useEffect(() => {
    filePathRef.current = filePath;
    // Follow the document that is actually open: Save As and Fork move it, and
    // a watcher left on the old path reports edits to a file nobody is reading.
    void getElectronAPI()?.watchFile?.(filePath)?.catch?.(() => {});
    // A different document cannot inherit the previous one's conflict.
    setDiskChange(null);
    setShowDiskConflict(false);
  }, [filePath]);

  // Take what is on disk, dropping the buffer. Used by the strip (where there
  // is nothing to drop) and by the dialog's explicit "discard mine".
  const reloadFromDisk = useCallback(() => {
    if (diskChange === null) return;
    const bytes = admitUnderCap(diskChange.content, fileName ?? "This document", diskChange.size, "reloaded");
    if (bytes !== null) {
      applyExternalDoc(diskChange.content);
      enterTier(diskChange.content, docRef.current.filePath, bytes);
    }
    setDiskChange(null);
    setShowDiskConflict(false);
  }, [diskChange, fileName, admitUnderCap, enterTier, applyExternalDoc]);

  // Keep both: save the buffer under a new name and leave the changed file
  // alone. The only resolution that destroys nothing.
  const saveCopyOfMine = useCallback(
    async (suggestedName: string) => {
      const saved = await handleSaveAs(suggestedName);
      // A cancelled save sheet answers { canceled: true }, not success: the
      // conflict still stands and the dialog stays.
      if (!saved?.success) return;
      // Save As re-points the document, and the effect on filePath clears the
      // conflict and re-aims the watcher at the copy.
      setShowDiskConflict(false);
    },
    [handleSaveAs]
  );

  const handlersRef = useRef({
    openFile: handleOpenFile,
    newFile: handleNewFile,
    exportPDF: exportPDF,
    save: handleSave,
    saveAs: handleSaveAs,
    fork: handleMakeCopy,
    reveal: handleReveal,
    exportHTML: exportHTML,
    fileOpened: (data: OpenResult) => void loadFile(data),
    settle: settleDocument,
    undoRedo: (d: "undo" | "redo") => runUndoRedo(d),
    print: printDocument,
    zoom: (step: number) => {
      void step;
    },
    pageWidth: (step: number) => {
      void step;
    },
  });
  useEffect(() => {
    // Kept current so the once-registered IPC listeners always call the latest
    // closures rather than the ones captured on first render.
    handlersRef.current.undoRedo = runUndoRedo;
    handlersRef.current.openFile = handleOpenFile;
    handlersRef.current.newFile = requestNewFile;
    handlersRef.current.save = handleSave;
    handlersRef.current.saveAs = handleSaveAs;
    handlersRef.current.fork = handleMakeCopy;
    handlersRef.current.reveal = handleReveal;
  }, [handleOpenFile, handleNewFile, requestNewFile, handleSave, handleSaveAs, handleMakeCopy, handleReveal, runUndoRedo]);

  // Apply the chosen color mode (system/light/dark) before first paint, and
  // keep "system" tracking the OS preference.
  useEffect(() => {
    applyColorMode(getColorMode());
    const stopWatch = watchSystemColorMode();
    // hand the stored auth token + server URL to the main-process sync engine,
    // then every other server's session
    pushSyncConfig();
    pushServerSessions();
    // themes follow the account: pull the cloud preset store for availability
    pullCloudThemes().then((pulled) => {
      if (pulled === false) pushCloudThemes();
    });
    return stopWatch;
  }, []);

  // Owner-pinned themes override the local choice while the doc is open
  useEffect(() => {
    if (enforcedLook && !documentsOpen) {
      // One set of tokens for the whole look: the owner's colours and spacing
      // in the faces their style and theme settle on (pinned-look.ts).
      applyTheme(pinnedLookTokens(enforcedLook) ?? enforcedLook.tokens);
      applyMarkdownStyle(enforcedLook.style);
      return () => {
        const store = loadThemeStore();
        applyTheme(findTheme(store, store.activeId).tokens);
        applyMarkdownStyle(activeMarkdownStyle(markdownStyleStoreOf(store)));
      };
    }
  }, [enforcedLook, documentsOpen]);

  // Boot: decide the first painted document — the OS-opened file, the one-time
  // welcome document, or a blank one — before rendering anything, so the wrong
  // doc never flashes. There is no demo document: a launch without a file opens
  // an empty page, never made-up content.
  useEffect(() => {
    const pending =
      getElectronAPI()?.getInitialFile?.() ?? Promise.resolve(null);
    pending
      .then(async (file) => {
        // A handler that answers with { error } instead of a payload must not
        // be mistaken for a file: loading it would blank the editor.
        //
        // Awaited so `booted` really does mean "the first document has landed":
        // draft recovery matches what it finds against the open path.
        // A file refused for its size shows the refusal and otherwise boots
        // as if nothing had been asked for.
        const refused = isTooLarge(file) ? file : null;
        if (refused) setRefusedDoc({ name: refused.name, size: refused.size });
        if (file && !isTooLarge(file) && typeof file.content === "string") {
          await loadFile(file);
        } else if (shouldShowWelcome({ openedFile: false })) {
          applyExternalDoc(WELCOME_DOC);
          assessRichSafety(WELCOME_DOC, null);
          markWelcomeSeen();
        } else {
          applyExternalDoc("");
          assessRichSafety("", null);
        }
      })
      // A rejected getInitialFile used to leave `booted` false forever, and
      // the pre-boot placeholder is an empty div: the app launched to a blank
      // window with no way out. An empty, editable page is a better answer.
      .catch((err) => {
        console.error("Markie: couldn't read the file to open at launch", err);
        applyExternalDoc("");
        assessRichSafety("", null);
      })
      .finally(() => setBooted(true));
  }, [loadFile, assessRichSafety, applyExternalDoc]);

  // Listen for Electron IPC events — each subscription returns an unsubscribe
  // so listeners don't accumulate on the long-lived ipcRenderer (HMR/remount).
  useEffect(() => {
    const api = getElectronAPI();
    if (!api) return;
    const closeRequests = closeGeneration;
    const offs = [
      api.onMenuOpenFile?.(() => handlersRef.current.openFile()),
      api.onMenuNewFile?.(() => handlersRef.current.newFile()),
      api.onMenuExportPDF?.((theme) => {
        if (liveDocsOpenRef.current) return;
        if (documentsOpenRef.current) { if (theme === "light") nativeCommandHandler.current("document-export-pdf"); }
        else handlersRef.current.exportPDF(theme ?? "dark");
      }),
      api.onSetMode?.((m) => { if (!documentsOpenRef.current && !liveDocsOpenRef.current) requestMode(m); }),
      api.onToggleStats?.(() => { if (!documentsOpenRef.current && !liveDocsOpenRef.current) setShowStats((s) => !s); }),
      api.onMenuCommandPalette?.(() => setShowPalette((v) => !v)),
      api.onMenuShortcuts?.(() => setShowHelp((v) => !v)),
      api.onMenuTheme?.(() => setShowTheme((v) => !v)),
      api.onMenuSettings?.((section) => {
        if (section) { setSettingsSection(section); setShowSettings(true); }
        else setShowSettings((v) => !v);
      }),
      api.onMenuLibrary?.(() => selectView("library")),
      api.onMenuGlobalSearch?.(() => { if (!document.querySelector(".markie-shell[inert], [role=dialog][aria-modal=true]")) setShowSearch(true); }),
      api.onDeepLink?.((url) => {
        // markie://auth?token=…&state=…&iss=… — Google sign-in returning via
        // the bridge. Anything on the machine can fire this deep link, so the
        // token is only adopted when it carries the single-use nonce minted
        // when we opened the browser, and when the server that issued it is
        // the one that sign-in was started against. See src/lib/auth-state.ts.
        try {
          const u = new URL(url);
          if (u.host === "auth" && u.searchParams.get("token")) {
            // The pending nonce names the server the sign-in was started
            // against, and `iss` has to agree with it. The token is stored for
            // that server and only ever sent to it.
            const link = resolveAuthDeepLink(url, { primaryOrigin: getServerURL() });
            if (!link.ok) {
              console.error(
                link.reason === "issuer-mismatch"
                  ? "markie://auth rejected: the token is not from the server the sign-in was started on"
                  : "markie://auth rejected: no matching sign-in was pending"
              );
              return;
            }
            if (link.origin && !isPrimaryServer(link.origin)) {
              setServerToken(link.origin, link.token);
              void authStoreFor(link.origin).refresh();
            } else {
              adoptAuthToken(link.token);
              void authStore.refresh(); // every auth-aware surface updates at once
            }
            refreshCollabRef.current();
            setShowSettings(false); // dismiss the sign-in modal — we're in now
            setLibRefreshKey((k) => k + 1); // Library can show cloud files now
            return;
          }
        } catch {
          // not a parseable deep link — fall through
        }
        setShowSettings(true);
      }),
      api.onMenuFormatTables?.(() =>
        !documentsOpenRef.current && !liveDocsOpenRef.current && docEditable && !document.querySelector('.markie-shell[inert], [role="dialog"][aria-modal="true"]') && editContent((prev) => formatMarkdownTables(prev))
      ),
      api.onMenuFind?.(() => {
        if (documentsOpenRef.current || liveDocsOpenRef.current) return;
        setFindWithReplace(false);
        setShowFind(true);
      }),
      api.onMenuPrint?.(() => { if (liveDocsOpenRef.current) return; if (documentsOpenRef.current) nativeCommandHandler.current("document-print"); else handlersRef.current.print(); }),
      api.onMenuZoom?.((step) => { if (liveDocsOpenRef.current) return; if (documentsOpenRef.current) documentShellRef.current?.commands?.execute(step > 0 ? "zoom-in" : step < 0 ? "zoom-out" : "view-zoom-reset"); else handlersRef.current.zoom(step); }),
      api.onMenuPageWidth?.((step) => { if (!documentsOpenRef.current && !liveDocsOpenRef.current) handlersRef.current.pageWidth(step); }),
      api.onMenuUndo?.(() => { if (liveDocsOpenRef.current) liveDocsUndoRedo("undo"); else if (!documentsOpenRef.current) handlersRef.current.undoRedo("undo"); }),
      api.onMenuRedo?.(() => { if (liveDocsOpenRef.current) liveDocsUndoRedo("redo"); else if (!documentsOpenRef.current) handlersRef.current.undoRedo("redo"); }),
      api.onMenuFindReplace?.(() => {
        if (documentsOpenRef.current || liveDocsOpenRef.current) return;
        setFindWithReplace(true);
        setShowFind(true);
      }),
      api.onMenuHistory?.(() => { if (liveDocsOpenRef.current) return; if (documentsOpenRef.current) documentShellRef.current?.commands?.execute("document-history"); else setShowHistory(true); }),
      api.onMenuSave?.(() => liveDocsOpenRef.current ? liveDocsShellRef.current?.save() : documentsOpenRef.current ? documentShellRef.current?.save() : handlersRef.current.save()),
      // The Live Docs area has no Save As, Duplicate, Reveal or Export yet.
      api.onMenuSaveAs?.(() => { if (liveDocsOpenRef.current) return; if (documentsOpenRef.current) documentShellRef.current?.save(true); else handlersRef.current.saveAs(); }),
      api.onMenuFork?.(() => { if (liveDocsOpenRef.current) return; if (documentsOpenRef.current) documentShellRef.current?.save(true); else handlersRef.current.fork(); }),
      api.onMenuReveal?.(() => { if (!documentsOpenRef.current && !liveDocsOpenRef.current) handlersRef.current.reveal(); }),
      api.onMenuExportHTML?.(() => { if (!documentsOpenRef.current && !liveDocsOpenRef.current) handlersRef.current.exportHTML(); }),
      api.onFileOpened?.((data) => handlersRef.current.fileOpened(data)),
      // A background reconciliation pass pushed a document's text or media.
      // Nothing else reports that: the pass is fire-and-forget, and the
      // server's own listing does not move when only local media state does.
      api.onLibraryChanged?.(() => setLibRefreshKey((k) => k + 1)),
      // One ticket covers every retained editor. Block input until recovery
      // finishes, and cancel rather than acknowledging an unconfirmed save.
      api.onAppWillClose?.((requestId) => {
        const generation = ++closeRequests.current;
        setClosingWindow(true);
        const current = () => generation === closeRequests.current;
        const cancel = () => { if (current()) api.appCloseCancel?.(requestId); };
        const timeout = setTimeout(() => {
          if (!current()) return;
          api.appCloseCancel?.(requestId);
          closeRequests.current++;
          setClosingWindow(false);
        }, 2200);
        void (async () => {
          try {
            // Unsaved Live Docs files keep the window open, with the area on
            // screen saying why.
            if (liveDocsShellRef.current && !liveDocsShellRef.current.prepareClose()) {
              openLiveDocs();
              cancel(); return;
            }
            if (documentsEnabled && (!documentShellRef.current || !await documentShellRef.current.prepareClose())) {
              cancel(); return;
            }
            if (documentsEnabled) {
              if (!await prepareMarkdownClose()) { cancel(); return; }
            } else await handlersRef.current.settle();
            if (current()) api.appCloseReady?.(requestId);
          } catch { cancel(); }
          finally { clearTimeout(timeout); if (current()) setClosingWindow(false); }
        })();
      }),
      api.onFileChangedOnDisk?.((data) => {
        // Ignore a change to a file we are no longer showing: the watcher can
        // fire once more between opening a new document and re-pointing.
        if (data.path !== filePathRef.current) return;
        if (data.tooLarge) {
          // The file outgrew the cap on disk. Main did not read it, so there
          // is nothing to reload; the buffer stays, and the strip says why.
          // A conflict still standing from an earlier, readable change is
          // about bytes that are gone: its Reload would land stale text and
          // its Overwrite would destroy the newer file.
          const name = data.path.split(/[\\/]/).pop() || data.path;
          setDiskChange(null);
          setShowDiskConflict(false);
          setRefusedDoc({ name, size: data.size, verb: "reloaded" });
          return;
        }
        // Readable again (it shrank back, or was rewritten): the refusal for
        // the reload it replaced no longer describes the file.
        setRefusedDoc((r) => (r?.verb === "reloaded" ? null : r));
        setDiskChange({ content: data.content, size: data.size });
      }),
    ];
    return () => { closeRequests.current++; offs.forEach((off) => off?.()); };
  }, [requestMode, selectView, editContent, documentsEnabled, prepareMarkdownClose, docEditable, openLiveDocs, liveDocsUndoRedo]);

  // The source editor's chunk, fetched while idle so the first switch to
  // Source view does not wait on it (src/components/source-editor.tsx).
  useEffect(() => {
    if (booted) preloadSourceEditor();
  }, [booted]);

  const commands = useMemo<AppCommand[]>(
    () => ([
      { id: "open", title: "Open File…", group: "File", shortcut: "⌘O", run: handleOpenFile },
      ...(documentsEnabled ? [
        { id: "new-markdown", title: "New Markdown document", group: "File", keywords: "md markdown", run: () => createDocument("markdown") },
        { id: "new-word", title: "New Word document", group: "File", keywords: "docx office", run: () => createDocument("docx") },
        { id: "new-text", title: "New text document", group: "File", keywords: "txt plain", run: () => createDocument("text") },
        { id: "new-darkmown", title: "New Darkmown document", group: "File", keywords: "wd interactive state", run: () => createDocument("darkmown") },
        ...(makeInteractiveAvailable && !documentsOpen && !plainText && !isCSVName(fileName) ? [{ id: "make-interactive", title: "Make interactive", group: "File", keywords: "darkmown wd live doc interactive convert copy checklist calculator", run: () => scheduleDocumentCommand("make-interactive") }] as AppCommand[] : []),
        { id: "private-vault", title: "Open Vault", group: "File", keywords: "locked private secure passphrase env keys secrets environment", run: openVault },
      ] as AppCommand[] : []),
      ...(documentsOpen ? documentMenuCommands.filter((item) => !item.id.startsWith("new-") && item.id !== "document-history" && documentShell?.commands?.enabledCommands.includes(item.id)).map((item): AppCommand => ({ id: item.id, title: `${item.group}: ${item.label}`, group: item.group === "View" ? "View" : item.group === "File" ? "File" : "Format", run: () => scheduleDocumentCommand(item.id) })) : []),
      { id: "save", title: "Save", group: "File", shortcut: "⌘S", run: () => liveDocsOpenRef.current ? liveDocsShellRef.current?.save() : documentsOpenRef.current ? documentShellRef.current?.save() : handleSave() },
      { id: "save-as", title: "Save As…", group: "File", shortcut: "⇧⌘S", run: () => documentsOpenRef.current ? documentShellRef.current?.save(true) : handleSaveAs() },
      { id: "fork", title: "Duplicate (Fork)", group: "File", shortcut: "⇧⌘D", keywords: "copy fork duplicate", run: () => documentsOpenRef.current ? documentShellRef.current?.save(true) : handleMakeCopy() },
      { id: "reveal", title: revealLabel, group: "File", shortcut: "⌥⌘R", keywords: "finder explorer folder show reveal drag locate", run: handleReveal },
      { id: "export-pdf-dark", title: "Export PDF (Dark)", group: "File", shortcut: "⇧⌘E", keywords: "print", run: () => exportPDF("dark") },
      { id: "export-pdf-light", title: "Export PDF (Light)", group: "File", keywords: "print", run: () => exportPDF("light") },
      { id: "export-html", title: "Export HTML", group: "File", run: exportHTML },
      ...(!documentsOpen ? exportFormatsFor(plainText ? "text" : "markdown").map((format): AppCommand => ({ id: `export-${format.id}`, title: `Export as ${format.label}`, group: "File", keywords: `export convert ${format.extension}`, run: () => void exportAs(format.id) })) : []),
      { id: "mode-view", title: "Rich Mode", group: "View", shortcut: "⌘1", keywords: "preview rich wysiwyg formatted view", run: () => requestMode("preview") },
      { id: "mode-edit", title: "Source Mode", group: "View", shortcut: "⌘2", keywords: "source raw markdown edit", run: () => setMode("edit") },
      { id: "mode-split", title: "Split Mode", group: "View", shortcut: "⌘3", keywords: "both side by side", run: () => requestMode("split") },
      { id: "stats", title: "Statistics", group: "View", shortcut: "⇧⌘I", keywords: "words count reading", run: () => setShowStats((v) => !v) },
      { id: "palette", title: "Command Palette", group: "View", shortcut: "⌘K", run: () => setShowPalette((v) => !v) },
      // Find lives in the source editor (CodeMirror owns ⌘F there). Surface it
      // as a command so it is discoverable from View mode, and say where it
      // lands rather than silently changing the view.
      // No longer "Find in Source": find works in whichever pane you are in,
      // so it no longer drags you into Split to reach the source editor.
      { id: "find", title: "Find…", group: "View", shortcut: "⌘F", keywords: "search find text", run: () => { if (documentsOpenRef.current) scheduleDocumentCommand("find"); else { setFindWithReplace(false); setShowFind(true); } } },
      { id: "find-replace", title: "Find and Replace…", group: "View", shortcut: "⌥⌘F", keywords: "search find replace all substitute", run: () => { if (documentsOpenRef.current) scheduleDocumentCommand("find"); else { setFindWithReplace(true); setShowFind(true); } } },
      ...(TERMINAL_ENABLED ? [{ id: "terminal", title: "Toggle Terminal", group: "View", shortcut: "⌃`", keywords: "shell console zsh bash powershell cmd", run: () => setShowTerminal((v) => !v) }] as AppCommand[] : []),
      { id: "copy-path", title: "Copy File Path", group: "File", keywords: "link location terminal clipboard", run: () => { const p = docRef.current.filePath; if (p) navigator.clipboard.writeText(p); } },
      { id: "copy-content", title: "Copy Document Contents", group: "File", keywords: "clipboard markdown text", run: () => navigator.clipboard.writeText(docRef.current.content) },
      { id: "format-tables", title: "Format Tables", group: "Format", shortcut: "⌥⌘T", keywords: "align prettify pipes", run: () => { if (docEditable && !documentsOpenRef.current && !document.querySelector('.markie-shell[inert]')) editContent((prev) => formatMarkdownTables(prev)); } },
      // One command per style template. Light and dark stay with the color
      // mode, which paints the chosen template's matching variant.
      ...THEME_TEMPLATES.map((t) => ({
        id: `theme-${t.id}`,
        title: `Theme: ${t.name}`,
        group: "Theme" as const,
        keywords: `template style color font typography ${t.description}`,
        run: () => {
          applyTemplate(t.id);
          pushCloudThemes();
        },
      })),
      // One command per Markdown style preset: how headings, lists, tables
      // and the rest are drawn, whatever the colours.
      ...MARKDOWN_STYLE_PRESETS.map((preset) => ({
        id: `markdown-style-${preset.id}`,
        title: `Markdown Style: ${preset.name}`,
        group: "Theme" as const,
        keywords: `markdown style look headings lists tables spacing ${preset.description}`,
        run: () => {
          applyMarkdownStyleChoice(preset.id);
          pushCloudThemes();
        },
      })),
      { id: "theme-settings", title: "Theme Settings…", group: "Theme", keywords: "color font preset style", run: () => setShowTheme(true) },
      { id: "settings", title: "Settings…", group: "File", shortcut: "⌘,", keywords: "account sign in sync login", run: () => setShowSettings(true) },
      { id: "agents", title: "Connect an Agent (MCP)…", group: "File", keywords: "mcp claude codex ai agent tools search documents", run: () => setShowAgents(true) },
      { id: "default-apps", title: "Default Apps for File Types…", group: "File", keywords: "open with finder double click default handler txt json yaml csv xml markdown associate", run: () => { setSettingsSection("files"); setShowSettings(true); } },
      { id: "global-search", title: "Search All Documents…", group: "File", shortcut: "⇧⌘F", keywords: "find files everywhere full text docx rtf word grep content global", run: () => setShowSearch(true) },
      { id: "library", title: "Library…", group: "File", shortcut: "⌘L", keywords: "documents cloud sync files recent projects organize workspace group", run: () => selectView("library") },
      { id: "browse", title: "Browse all documents…", group: "File", keywords: "all files device skills index find", run: () => selectView("browse") },
      { id: "cloud", title: "Cloud…", group: "File", keywords: "synced shared sharing people cloud sync backup invited", run: () => selectView("cloud") },
      { id: "skills", title: "Skills & agent files…", group: "File", keywords: "claude agents codex gemini cursor instructions", run: () => selectView("skills") },
      { id: "new-file", title: "New file", group: "File", shortcut: "⌘N", keywords: "blank create empty document", run: requestNewFile },
      // Ungated on purpose: this used to vanish from the palette exactly when
      // the user could not work out how to share, which is when they search for
      // it. ShareGate explains whatever is missing.
      { id: "share", title: "Share…", group: "File", keywords: "collaborate invite live people sync cloud link", run: () => documentsOpenRef.current ? documentShellRef.current?.share() : setShowShare(true) },
      { id: "history", title: "History…", group: "File", keywords: "versions restore snapshot revert previous", run: () => documentsOpenRef.current ? scheduleDocumentCommand("document-history") : setShowHistory(true) },
      { id: "shortcuts", title: "Keyboard Shortcuts", group: "Help", shortcut: "⌘/", keywords: "help keys", run: () => setShowHelp((v) => !v) },
      ...(liveDocsAreaAvailable ? [{ id: "live-docs", title: "Live Docs…", group: "File", keywords: "darkmown projects site wd skin api edit folder", run: openLiveDocs }] as AppCommand[] : []),
      ...(liveDocsPreviewAvailable ? [{ id: "live-docs-preview", title: "Open Darkmown project preview…", group: "File", keywords: "darkmown live docs site project dev server localhost wd run", run: () => { void openLiveDocsPreview(); } }] as AppCommand[] : []),
    ] satisfies AppCommand[]).filter((command) => {
      if (command.id === "format-tables" && !docEditable) return false;
      // The Live Docs area offers what does not need a document on screen.
      if (liveDocsOpen) return LIVE_DOCS_COMMANDS.has(command.id) || command.id.startsWith("new-") || command.id.startsWith("theme-");
      if (!documentsOpen) return true;
      if (["find", "find-replace"].includes(command.id)) return !!documentShell?.commands?.enabledCommands.includes("find");
      if (command.id === "history") return !!documentShell?.commands?.enabledCommands.includes("document-history");
      return !["reveal", "export-pdf-dark", "export-pdf-light", "export-html", "mode-view", "mode-edit", "mode-split", "stats", "copy-path", "copy-content", "format-tables"].includes(command.id);
    }),
    [
    requestMode,
      handleOpenFile,
      handleSave,
      handleSaveAs,
      handleMakeCopy,
      handleReveal,
      revealLabel,
      exportPDF,
      exportHTML,
      exportAs,
      plainText,
      requestNewFile,
      selectView,
      editContent,
      documentsEnabled,
      documentsOpen,
      createDocument,
      makeInteractiveAvailable,
      fileName,
      openVault,
      documentShell,
      scheduleDocumentCommand,
      docEditable,
      liveDocsPreviewAvailable,
      openLiveDocsPreview,
      liveDocsAreaAvailable,
      liveDocsOpen,
      openLiveDocs,
    ]
  );

  // Which pane the find bar searches. Rebuilt whenever the pane behind it
  // changes so it can never address an editor that has been torn down.
  const findPane: "rich" | "source" =
    mode === "edit" ? "source" : mode === "preview" ? "rich" : lastPane;
  const findTarget = useMemo(() => {
    if (findPane === "source") {
      return sourceHandle ? sourceHandle.findTarget() : null;
    }
    return richEditor ? richFindTarget(richEditor) : null;
  }, [findPane, sourceHandle, richEditor]);

  const closeFind = useCallback(() => setShowFind(false), []);

  // Appearance follows the document, so opening a different file does not
  // inherit the last one's font. Keyed by path where there is one, since that
  // survives a re-sync.
  const appearanceStore = appearanceKey(filePath ?? fileName);
  useEffect(() => {
    try {
      const raw = window.localStorage.getItem(appearanceStore);
      setAppearance(normalizeAppearance(raw ? JSON.parse(raw) : null));
    } catch {
      // Unreadable or absent: the default is a perfectly good answer.
      setAppearance(DEFAULT_APPEARANCE);
    }
  }, [appearanceStore]);

  const changeAppearance = useCallback(
    (next: DocAppearance) => {
      const clean = normalizeAppearance(next);
      setAppearance(clean);
      try {
        window.localStorage.setItem(appearanceStore, JSON.stringify(clean));
      } catch {
        // Out of quota or private mode: it still applies for this session.
      }
    },
    [appearanceStore]
  );

  // ⌘+ / ⌘- / ⌘0 are the same document zoom the toolbar shows a percentage
  // for, so the menu and the toolbar always report one number. Deliberately
  // not Electron's { role: "zoomIn" }, which scales the entire interface.
  const handleZoom = useCallback(
    (step: number) => {
      // 0 means "actual size"; anything else is one step in that direction.
      setAppearance((prev) => {
        const next = normalizeAppearance({
          ...prev,
          zoom:
            step === 0
              ? DEFAULT_APPEARANCE.zoom
              : stepZoom(prev.zoom, step > 0 ? 1 : -1),
        });
        try {
          window.localStorage.setItem(appearanceStore, JSON.stringify(next));
        } catch {
          // Out of quota or private mode: it still applies for this session.
        }
        return next;
      });
    },
    [appearanceStore]
  );

  // The View menu's Wider/Narrower Page, mirroring handleZoom: one step along
  // the width presets, persisted the same way.
  const handlePageWidth = useCallback(
    (step: number) => {
      setAppearance((prev) => {
        const next = normalizeAppearance({
          ...prev,
          width: stepWidth(prev.width, step > 0 ? 1 : -1),
        });
        try {
          window.localStorage.setItem(appearanceStore, JSON.stringify(next));
        } catch {
          // Out of quota or private mode: it still applies for this session.
        }
        return next;
      });
    },
    [appearanceStore]
  );

  // Zoom and page width are declared after the IPC handlers are registered,
  // so they are the ones that still have to be kept current here.
  useEffect(() => {
    handlersRef.current.zoom = handleZoom;
    handlersRef.current.pageWidth = handlePageWidth;
  }, [handleZoom, handlePageWidth]);

  // A trackpad pinch (or ctrl + scroll) is the same zoom as ⌘+ and ⌘-, for
  // Markdown and for every document editor. Overlays keep their own scroll.
  useEffect(() => {
    const pinch = createPinchZoom((direction) => {
      if (documentsOpenRef.current) documentShellRef.current?.commands?.execute(direction > 0 ? "zoom-in" : "zoom-out");
      else handlersRef.current.zoom(direction);
    });
    const onWheel = (event: WheelEvent) => {
      if (!event.ctrlKey) return;
      event.preventDefault();
      if (document.querySelector('.markie-shell[inert], [role="dialog"][aria-modal="true"]')) return;
      pinch(event);
    };
    window.addEventListener("wheel", onWheel, { passive: false });
    return () => window.removeEventListener("wheel", onWheel);
  }, []);


  if (!booted) {
    return <div className="h-screen bg-background" />;
  }

  // One resolution, every consumer: the banner, the rich pane, and the source
  // pane all read the same answer instead of each deciding for itself.
  const shareBanner = shareBannerFor(roleState, sharedBy);

  // One answer for what the left edge is showing, read by the panel, the
  // formatting rail and the activity bar alike.
  const leftState = {
    view: leftView,
    panelOpen: showLibrary,
    richVisible: mode === "preview" || mode === "split",
    canEdit: docEditable,
  };
  const cloudOpen = showSidePanel(leftState) && leftView === "cloud";
  const sidePanelOpen = showSidePanel(leftState) && isPanelView(leftView) && !cloudOpen;
  const renderLibraryPanel = (presentation: "panel" | "workspace") => (
    <Library
      key={leftView}
      view={leftView as typeof leftView & ("library" | "browse" | "cloud" | "skills")}
      presentation={presentation}
      onClose={() => setShowLibrary(false)}
      onOpenPath={presentation === "workspace" ? (path) => { setShowLibrary(false); openPath(path); } : openPath}
      onOpenFile={presentation === "workspace" ? () => { setShowLibrary(false); handleOpenFile(); } : handleOpenFile}
      onAddPaths={addPaths}
      onSignIn={() => setSignInReason("sync")}
      onManageShare={handleManageShare}
      onSyncChanged={refreshCollab}
      activePath={documentsOpen || liveDocsOpen ? null : filePath}
      accountId={account?.id ?? null}
      refreshKey={libRefreshKey}
      documentRecords={documentShell?.records}
      activeDocumentId={documentsOpen && !liveDocsOpen ? documentShell?.selectedId : undefined}
      onOpenDocument={documentsEnabled ? (record) => { if (presentation === "workspace") setShowLibrary(false); void openDocument(record); } : undefined}
      onCreateDocument={documentsEnabled ? (format) => { if (presentation === "workspace") setShowLibrary(false); void createDocument(format); } : undefined}
      onOpenDefaultApps={() => { setSettingsSection("files"); setShowSettings(true); }}
      renderCloudDocuments={documentsEnabled ? (query, cloudPresentation) => <Suspense fallback={<p role="status" className="px-2 py-2 text-xs text-muted">Loading cloud documents…</p>}><DocumentCloudLibrary query={query} presentation={cloudPresentation} onOpen={(id) => void openCloudDocument(id)} /></Suspense> : undefined}
      retainedDocument={documentsEnabled ? { name: fileName ?? "Untitled.md", path: filePath, dirty: isDirty, selected: !documentsOpen && !liveDocsOpen, onSelect: () => { void leaveDocuments(); } } : undefined}
    />
  );

  return (
    <div inert={closingWindow} aria-busy={addingFiles || closingWindow} className="markie-shell h-screen flex flex-col bg-background relative">
      <Toolbar
        onCommands={documentsEnabled ? () => setShowPalette(true) : undefined}
        documentMode={documentsOpen && !liveDocsOpen}
        projectMode={liveDocsOpen}
        onSave={liveDocsOpen ? (liveDocsShell?.activeDirty ? () => liveDocsShellRef.current?.save() : undefined) : documentsOpen && documentShell?.hasSession && !documentShell.private ? () => documentShell.save() : undefined}
        onOpenFile={handleOpenFile}
        openFileDisabled={documentsEnabled && !getElectronAPI() && !documentShell?.ready}
        onExportPDF={exportPDF}
        onDocumentExportPDF={documentsOpen && !documentShell?.private && !documentShell?.busy && !documentShell?.commands?.modalOpen && documentShell?.commands?.enabledCommands.includes("document-export-pdf") ? () => runDocumentCommand("document-export-pdf") : undefined}
        onSaveAs={() => documentsOpen ? documentShellRef.current?.save(true) : handleSaveAs()}
        onExportHTML={exportHTML}
        exportFormats={documentsOpen ? undefined : exportFormatsFor(plainText ? "text" : "markdown")}
        onExportFormat={documentsOpen ? undefined : (format) => void exportAs(format)}
        // Copy all copies the Markdown or text workspace's document; a Word,
        // RTF or ODT session has no single text form to put there.
        copyText={documentsOpen ? undefined : content}
        readCopyText={copyMarkdown}
        exporting={documentsOpen ? !!documentShell?.busy : exporting}
        fileName={liveDocsOpen ? liveDocsShell?.activeName ?? liveDocsShell?.projectName ?? "Live Docs" : documentsOpen ? documentShell?.name ?? null : fileName}
        isDirty={liveDocsOpen ? !!liveDocsShell?.activeDirty : documentsOpen ? !!documentShell?.dirty : isDirty}
        canRename={!documentsOpen && !liveDocsOpen && filePath !== null}
        onRename={handleRename}
        onShare={() => documentsOpen ? documentShellRef.current?.share() : handleShareClick()}
        canShare={documentsOpen ? !!documentShell?.hasSession && !documentShell.private : canShare}
        onThemePresets={() => setShowTheme(true)}
        live={!documentsOpen && !liveDocsOpen && !!collabCfg}
        liveStatus={liveStatus}
        peers={documentsOpen || liveDocsOpen ? [] : peers}
        themeLocked={!documentsOpen && !liveDocsOpen && !!enforcedTheme}
      />

      <div className="markie-workspace flex-1 flex overflow-hidden">
        {/* Far-left app nav */}
        <ActivityBar
          activeView={leftView}
          panelOpen={showLibrary}
          onSelectView={selectView}
          canFormat={!documentsOpen && !liveDocsOpen && (mode === "preview" || mode === "split")}
          onNewFile={requestNewFile}
          onAgents={() => setShowAgents(true)}
          onShortcuts={() => setShowHelp((v) => !v)}
          onAccount={() => setShowSettings(true)}
          onSearch={() => setShowSearch(true)}
          onVault={documentsEnabled ? () => void openVault() : undefined}
          vaultActive={documentsOpen && !liveDocsOpen && !cloudOpen && !!documentShell?.private}
          // A second click goes back to the pane underneath. Under the Cloud
          // page the area is not on screen, so a click brings it back.
          onLiveDocs={liveDocsAreaAvailable ? () => { if (liveDocsOpen && !cloudOpen) leaveLiveDocs(); else openLiveDocs(); } : undefined}
          liveDocsActive={liveDocsOpen && !cloudOpen}
        />

        {/* Docked side panel (Library / Browse / Skills). Cloud now owns the
            main workspace so snapshots and sync are not squeezed into a
            file-picker column. */}
        {sidePanelOpen && renderLibraryPanel("panel")}
        {cloudOpen && renderLibraryPanel("workspace")}

        {/* Document column: the access strip sits above both panes, because it
            explains something about the document, not about one view of it. */}
        <div inert={documentsOpen || cloudOpen || liveDocsOpen} style={documentsOpen || cloudOpen || liveDocsOpen ? { display: "none" } : undefined} className="flex-1 min-w-0 flex flex-col overflow-hidden">
          <ShareBanner
            view={shareBanner}
            error={forkError}
            onDismissError={() => setForkError(null)}
            onMakeCopy={handleMakeCopy}
          />
          {updateWaiting && (
            <UpdateStrip
              // "Clean" has to mean nothing is at risk, not merely that the
              // buffer looks saved. A file whose push was rejected holds
              // changes the server never took, and opening it produces a clean
              // buffer over exactly the content a one-click pull would destroy.
              kind={
                isDirty ||
                updateWaiting.syncState === "conflict" ||
                updateWaiting.syncState === "unpushed"
                  ? "dirty"
                  : "clean"
              }
              busy={updateBusy}
              error={updateError}
              onUpdate={handlePullUpdate}
              onReview={() => setShowConflict(true)}
            />
          )}

          {/* Unsaved work from a session that ended badly. Offered once, above
              the document, and only for the document that is open. */}
          {saveGuard.recovered && (
            <DraftStrip
              savedAt={saveGuard.recovered.savedAt}
              onRestore={() => {
                const entry = saveGuard.recovered;
                if (!entry) return;
                // The offer stays until the restore lands. A draft over the
                // cap is refused, and taking the offer down first left the
                // only copy of it with no way back from the window.
                void loadFile({
                  name: entry.name ?? "untitled.md",
                  content: entry.content,
                  path: entry.path,
                  unsaved: true,
                }).then((landed) => {
                  if (landed) saveGuard.acceptRecovered();
                });
              }}
              onDiscard={saveGuard.discardRecovered}
            />
          )}

          {/* Something else edited this file. With a clean buffer the reload
              cannot cost anything, so it is a strip; with unsaved work it is a
              real decision and opens the dialog. */}
          {diskChange !== null && (
            <DiskChangeStrip
              fileName={fileName ?? "This document"}
              onReload={() =>
                diskChangeKind(isDirty) === "clean"
                  ? reloadFromDisk()
                  : setShowDiskConflict(true)
              }
            />
          )}

          {/* The document is over the size line for the rich pane, or the last
              open was refused for its size (src/lib/doc-tiers.ts). */}
          {largeDocSize !== null && <LargeDocStrip size={largeDocSize} />}
          {refusedDoc !== null && (
            <TooLargeStrip
              size={refusedDoc.size}
              verb={refusedDoc.verb}
              fileName={refusedDoc.name}
              onDismiss={() => setRefusedDoc(null)}
            />
          )}

          {/* The formatting row, above the document and below the app chrome,
              where every editor puts it. */}
          {!plainText && <DocToolbar
            editor={richEditor}
            appearance={appearance}
            onAppearance={changeAppearance}
            onPrint={printDocument}
            onHistory={filePath ? () => setShowHistory(true) : undefined}
            canEdit={docEditable}
          />}

          <div
            data-markie-document-area
            style={appearanceVars(appearance) as React.CSSProperties}
            className={`markie-document-area relative flex-1 min-h-0 min-w-0 overflow-hidden ${
              mode === "split"
                ? "markie-document-area--split grid grid-cols-[minmax(0,0.96fr)_minmax(0,1.04fr)] max-[820px]:grid-cols-[minmax(0,0.94fr)_minmax(0,1.06fr)]"
                : "markie-document-area--single flex"
            }`}
          >
            <FindBar
              open={showFind}
              withReplace={findWithReplace}
              target={findTarget}
              // The source pane is also locked during a live Markdown session,
              // because shared edits have to travel through the rich pane's
              // Yjs doc. A plain-text live session edits through this pane
              // itself, so replace stays available there.
              canReplace={
                docEditable && (plainText || !(findPane === "source" && !!collabCfg))
              }
              revision={content}
              onClose={closeFind}
            />

            {/* Comments on a local markdown file, super-nightly only. A live
                cloud document keeps its own comment layer instead. */}
            {nightlyFeaturesEnabled() && isCommentableDoc(filePath) && !collabCfg && largeDocSize === null ? (
              <LocalComments key={filePath} path={filePath!} content={content} mode={mode} richEditor={richEditor} sourceHandle={sourceHandle} canComment={docEditable} />
            ) : null}

            {/* Editor pane */}
            {(mode === "edit" || mode === "split") && (
              <div
                data-markie-source-pane
                onFocusCapture={() => setLastPane("source")}
                className={`${
                  mode === "split" ? "markie-pane-divider" : ""
                } markie-source-pane h-full min-w-0 w-full flex-1 overflow-hidden flex flex-col`}
              >
                {collabCfg && !plainText && <LiveSourceBanner />}
                {plainText && canShare && !collabCfg && <p className="px-3 py-2 text-xs text-muted border-b border-border">{csvFile ? "A CSV syncs as a file." : "Plain text syncs as a file until a live session starts."}</p>}
                {liveUnavailable && <LiveUnavailableNote />}
                <div className="flex-1 min-h-0 overflow-hidden">
                  {plainText && collabCfg ? (
                    <TextCollabEditor
                      key={`live-text:${collabCfg.docId}:${collabCfg.readonly}:${tokenTag(collabCfg.token)}`}
                      value={content}
                      onChange={editContent}
                      collab={collabCfg}
                      readOnly={!docEditable}
                      onReady={setSourceHandle}
                      onPeersChange={handlePeersChange}
                      onCollabStatus={handleCollabStatus}
                    />
                  ) : csvFile ? (
                    <CsvTable
                      key={filePath ?? fileName ?? "untitled"}
                      text={content}
                      name={fileName ?? undefined}
                      readOnly={!docEditable}
                      onChange={editContent}
                      view={csvView}
                      onViewChange={setCsvView}
                      // The source editor only knows "\n": it is given plain
                      // lines, and what it hands back gets the file's own line
                      // ending and BOM again.
                      renderText={() => (
                        <SourceEditor
                          value={plainEditorText(content)}
                          plainText
                          onChange={(next) => editContent((previous) => restoreTextShape(previous, next))}
                          onReady={setSourceHandle}
                          readOnly={!docEditable}
                        />
                      )}
                    />
                  ) : (
                    <SourceEditor
                      value={content}
                      plainText={plainText}
                      onChange={editContent}
                      onReady={setSourceHandle}
                      // Read-only for two separate reasons: the rich pane owns the
                      // shared document while a session is live, and a viewer may
                      // not edit at all.
                      readOnly={!!collabCfg || !docEditable}
                    />
                  )}
                </div>
              </div>
            )}

            {/* Rich View pane with format rail */}
            {(mode === "preview" || mode === "split") && (
              <div
                data-markie-rich-pane
                onFocusCapture={() => setLastPane("rich")}
                className="markie-rich-pane h-full min-w-0 w-full flex-1 overflow-hidden flex"
              >
                {showFormatRail(leftState) && (
                  <FormatRail editor={richEditor} disabled={formatRailDisabled(leftState)} />
                )}
                <RichSectionRail editor={richEditor} />
                <div className="flex-1 min-w-0 h-full overflow-hidden flex flex-col">
                  {richBlocked && !collabCfg && (
                    <RichLossBanner
                      risks={richLossy ?? []}
                      onEditSource={() => setMode("edit")}
                      onOverride={overrideRichSafety}
                    />
                  )}
                  {richPreparing && !collabCfg && <RichPreparingNote />}
                  {liveUnavailable && <LiveUnavailableNote />}
                  {liveRichRefused && <LiveFileRefusalNote />}
                  <div className="flex-1 min-h-0">
                  <ErrorBoundary
                    fallback={(_error, reset) => (
                      <RichPaneError
                        onSwitchToSource={() => {
                          reset();
                          setMode("edit");
                        }}
                        onReload={() => window.location.reload()}
                      />
                    )}
                  >
                    <RichView
                      key={
                        collabCfg
                          ? `live:${collabCfg.docId}:${collabCfg.readonly}:${tokenTag(collabCfg.token)}`
                          : "solo"
                      }
                      value={content}
                      onChange={editRichContent}
                      onEditorReady={setRichEditor}
                      collab={collabCfg}
                      readOnly={!docEditable || !richArmed}
                      canModerate={roleState === "owner"}
                      onPeersChange={handlePeersChange}
                      onCollabStatus={handleCollabStatus}
                      onFlushReady={handleFlushReady}
                    />
                  </ErrorBoundary>
                  </div>
                </div>
              </div>
            )}
          </div>
        </div>
        {documentsEnabled ? <div inert={!documentsOpen || cloudOpen || liveDocsOpen} style={!documentsOpen || cloudOpen || liveDocsOpen ? { display: "none" } : undefined} className="flex-1 min-w-0 min-h-0 overflow-hidden">
          {documentsOpen && forkError ? <div role="alert" className="px-3 py-2 border-b border-border text-sm text-foreground bg-surface">{forkError}<button type="button" className="ml-3 text-muted" onClick={() => setForkError(null)}>Dismiss</button></div> : null}
          <Suspense fallback={<p role="status" className="p-4 text-sm text-muted">Loading document tools…</p>}>
            <DocumentEditor embedded active={documentsOpen && !cloudOpen && !liveDocsOpen} onActivate={requestNativeDocument} onShellChange={updateDocumentShell} />
          </Suspense>
        </div> : null}
        {/* The Live Docs area: mounted on first open and kept mounted, so a
            project and its unsaved tabs survive a trip to another pane. */}
        {liveDocsAreaAvailable && liveDocsMounted ? <div data-markie-live-docs-pane inert={!liveDocsOpen || cloudOpen} style={!liveDocsOpen || cloudOpen ? { display: "none" } : undefined} className="flex-1 min-w-0 min-h-0 overflow-hidden">
          <Suspense fallback={<p role="status" className="p-4 text-sm text-muted">Loading Live Docs…</p>}>
            <LiveDocsArea active={liveDocsOpen && !cloudOpen} onShellChange={updateLiveDocsShell} />
          </Suspense>
        </div> : null}
      </div>

      {/* Mounted on first open and kept mounted: unmounting the panel kills its
          shells, so "Hide terminal" used to end every running command. Hidden
          with display:none instead; `contents` keeps the visible panel laid out
          exactly as if the wrapper were not there. */}
      {TERMINAL_ENABLED && terminalMounted && (
        <div className={showTerminal ? "contents" : "hidden"}>
          <TerminalPanel
            context={{
              cwd: filePath ? pathDirname(filePath) : null,
              filePath,
            }}
            onClose={() => setShowTerminal(false)}
          />
        </div>
      )}

      {showStats && (
        <StatsPanel content={content} onClose={() => setShowStats(false)} />
      )}

      {liveDocsChoice && (
        <LiveDocsPreviewPanel
          key={liveDocsChoice.id}
          choice={liveDocsChoice.choice}
          // The native view draws over every overlay, so it steps aside for them.
          suspended={showPalette || showSearch || showHelp || showSettings || showTheme || showNewDocument}
          onClose={() => setLiveDocsChoice(null)}
        />
      )}

      {showPalette && (
        <CommandPalette commands={commands} onClose={() => setShowPalette(false)} />
      )}
      {showSearch && (
        <GlobalSearch onOpenPath={openPath} onClose={() => setShowSearch(false)} />
      )}
      {showNewDocument && documentsEnabled && (
        <NewDocumentModal
          onClose={() => setShowNewDocument(false)}
          onCreate={(format) => { setShowNewDocument(false); void createDocument(format); }}
        />
      )}
      {showHelp && (
        <ShortcutsHelp commands={commands} onClose={() => setShowHelp(false)} />
      )}
      {showTheme && (
        <Settings
          initialSection="appearance"
          onClose={() => {
            setShowTheme(false);
            setLibRefreshKey((k) => k + 1);
            refreshCollab(); // sign-in/out changes live eligibility
          }}
        />
      )}
      {showSettings && (
        <Settings
          key={settingsSection ?? "account"}
          initialSection={settingsSection}
          onClose={() => {
            setShowSettings(false);
            setSettingsSection(undefined);
            setLibRefreshKey((k) => k + 1);
            refreshCollab(); // sign-in/out changes live eligibility
          }}
        />
      )}
      {signInReason && (
        <SignInDialog
          reason={signInReason}
          onClose={() => setSignInReason(null)}
          onDone={() => {
            setLibRefreshKey((k) => k + 1); // cloud files can be listed now
            refreshCollab(); // sign-in changes live eligibility
          }}
        />
      )}
      {showShare && (
        <ShareGate
          filePath={filePath}
          fileName={fileName}
          content={content}
          onClose={() => setShowShare(false)}
          onChanged={refreshCollab}
        />
      )}
      {showDiskConflict && diskChange !== null && (
        <DiskConflictDialog
          fileName={fileName ?? "This document"}
          localContent={currentMarkdown()}
          diskContent={diskChange.content}
          onClose={() => setShowDiskConflict(false)}
          onSaveCopy={saveCopyOfMine}
          onOverwrite={() => {
            // Keep the buffer and let the normal save run; force skips the
            // save-time prompt for the question the dialog just answered.
            setDiskChange(null);
            setShowDiskConflict(false);
            void handlersRef.current.save({ force: true });
          }}
          onDiscardMine={reloadFromDisk}
        />
      )}
      {showConflict && filePath && (
        <ConflictDialog
          // The dialog resolves its diff once, on mount. Without a key per
          // document it kept showing the first file it was ever opened for.
          key={filePath ?? "none"}
          filePath={filePath}
          fileName={fileName ?? "this document"}
          // The buffer, not the file on disk: unsaved text is what a pull would
          // actually cost, so it is what gets counted.
          localContent={content}
          onClose={() => setShowConflict(false)}
          onResolved={handleConflictResolved}
          onChanged={() => setLibRefreshKey((k) => k + 1)}
        />
      )}
      {manageShare && (
        <ShareDialog
          key={`manage:${manageShare.docId}`}
          docId={manageShare.docId}
          fileName={manageShare.name}
          onClose={() => setManageShare(null)}
          // membership changed → refresh the Cloud page's counts
          onChanged={() => setLibRefreshKey((k) => k + 1)}
        />
      )}

      {showHistory && filePath && nightlyFeaturesEnabled() && (
        <Suspense fallback={null}>
          <VersionHistoryView
            filePath={filePath}
            fileName={fileName ?? "this document"}
            currentContent={content}
            dirty={isDirty}
            onClose={() => setShowHistory(false)}
            onRestore={(versionContent) => {
              setShowHistory(false);
              // Same as the dialog below: loaded as unsaved, never written.
              void loadFile({ name: fileName ?? "untitled.md", content: versionContent, path: filePath, unsaved: true });
            }}
          />
        </Suspense>
      )}
      {showHistory && filePath && !nightlyFeaturesEnabled() && (
        <HistoryDialog
          filePath={filePath}
          fileName={fileName ?? "this document"}
          onClose={() => setShowHistory(false)}
          onRestore={(versionContent) => {
            setShowHistory(false);
            // Loaded as unsaved, never written: reading history must not be
            // able to cost anyone the document they were looking at.
            void loadFile({
              name: fileName ?? "untitled.md",
              content: versionContent,
              path: filePath,
              unsaved: true,
            });
          }}
        />
      )}

      {showAgents && <AgentsDialog onClose={() => setShowAgents(false)} onSecretShownChange={(shown) => { agentSecretShownRef.current = shown; }} />}

      <UpdateToast />

      {/* Drag overlay */}
      {isDragging && (
        <div className="drop-overlay">
          <div className="drop-overlay-inner">
            <div className="text-2xl mb-2">{documentsEnabled ? "Drop a document" : "Drop markdown file"}</div>
            <div className="text-sm opacity-60">{documentsEnabled ? "Word, Markdown, text and supported document files" : ".md, .markdown, .mdx, .txt"}</div>
          </div>
        </div>
      )}
    </div>
  );
}
