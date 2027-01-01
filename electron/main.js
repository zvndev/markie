const {
  app,
  BrowserWindow,
  clipboard,
  crashReporter,
  dialog,
  ipcMain,
  Menu,
  protocol,
  net,
  shell,
  session,
  safeStorage,
  systemPreferences,
  WebContentsView,
} = require("electron");
const path = require("path");
const fs = require("fs");
const url = require("url");
const { initializePrivateReleaseIdentity, createPrivateReleaseGate, writePrivatePreflightReady, AUTH_ORIGIN: PRIVATE_AUTH_ORIGIN } = require("./private-release");
const privateReleaseConfig = initializePrivateReleaseIdentity({ app, metadata: require("../package.json") });
let privateUpdateCancellation = null;
const { initializeDesktopIdentity, desktopStartUrl, isStableDesktopAuthUrl } = require("./desktop-preview.cjs");
const { isPreview: isDesktopPreview } = privateReleaseConfig ? { isPreview: false } : initializeDesktopIdentity({ app, metadata: require("../package.json") });
const privateRelease = createPrivateReleaseGate({ config: privateReleaseConfig, userData: app.getPath("userData"), safeStorage, onLock: () => {
  pendingFilePath = null; pendingDeepLink = null; rendererReady = false; currentDocPath = null; stopWatchingOpenFile(); documentMenu.reset();
  try { privateUpdateCancellation?.cancel(); if (autoUpdater) autoUpdater.requestHeaders = {}; } catch { /* No active private download. */ }
  try { sync.setConfig({ token: null, serverURL: PRIVATE_AUTH_ORIGIN, userId: null }); } catch { /* Already locked. */ }
  try { terminal.killAll(); } catch { /* No active terminal. */ }
  try { stopLiveDocsPreviewNow(); } catch { /* No preview running. */ }
  try { closeLiveDocsProjectNow(); } catch { /* No project open. */ }
  if (mainWindow && !mainWindow.isDestroyed()) { documentFiles.releaseOwner(mainWindow.webContents.id); mainWindow.webContents.reload(); }
} });
const autoUpdater = isDesktopPreview ? null : require("electron-updater").autoUpdater;
const { setTrustedOrigins, isAllowedServerOrigin, canonicalCloudOrigin, DEFAULT_SERVER } = require("./share-origin");
const { fetchSharedDoc } = require("./share-open");
const { createServerStore } = require("./servers");
const { serverRequest } = require("./server-request");
const { withSafeDocExtension, SAFE_DOC_EXTENSION } = require("./doc-names");
const { classifyDeepLink, cloudDocId, isAuthDeepLink, sourceHint } = require("./deep-links");
const { dialogStartDir } = require("./dialog-start");
const { createFileGrants } = require("./file-grants");
const { createDocumentFileService, findNativeDocumentLaunchFile, registerDocumentFileIpc, DOCUMENT_EXTENSIONS } = require("./document-files.cjs");
const { linuxWindowIcon } = require("./linux-desktop");
const docTiers = require("./doc-tiers");
const { hasUtf16Bom, needsBytePreservingText } = require("./text-byte-route");
const { createDiskMemory } = require("./disk-memory");
const { ASSET_SCHEME, buildAppCsp } = require("./csp");
const { withConnectOrigins } = require("./csp");
const localAssets = require("./local-assets");
const { desktopUpdatePolicy, shouldSetupAutoUpdate } = require("./update-policy");
const { guardedLogger } = require("./updater-logging");
const { updateHarnessFeed } = require("./update-harness");
const {
  readBetaOptIn,
  readChannelPrefs,
  settleLeftEarly,
  updaterSettingsFor,
  writeBetaOptIn,
} = require("./update-channel");
const {
  createCrashReporter,
  readCrashConsent,
  writeCrashConsent,
} = require("./crash-reporting");
const { createCrashLog } = require("./crash-log");
const { guardStdio, isBrokenPipeError } = require("./stdio-guard");
const { createPdfExporter, ensureExtension } = require("./export-pdf");
const { createLinkPreviews } = require("./link-preview");
const { externalWebTarget } = require("./external-web.cjs");
const { darkmownLinkTarget, createSrcdocNavigationGuard, markdownGrantFolder, createDarkmownPictureScopes, createLinkGate } = require("./darkmown-preview");
const { createIpcHandler, errorMessage } = require("./ipc-result");
const { writeFileAtomic: writeAuthorizedFileAtomic } = require("./atomic-write");
function writeFileAtomic(...args) {
  if (!privateRelease.authorized()) throw new Error("Private release authorization is required.");
  return writeAuthorizedFileAtomic(...args);
}
if (privateReleaseConfig) for (const method of ["showOpenDialog", "showSaveDialog"]) {
  const original = dialog[method].bind(dialog);
  dialog[method] = async (...args) => {
    if (!privateRelease.authorized()) return { canceled: true, filePaths: [] };
    const result = await original(...args);
    return privateRelease.authorized() ? result : { canceled: true, filePaths: [] };
  };
}
const { createHistory } = require("./history");
const { saveConflictAction } = require("./save-conflict");
const { createCloseFlusher } = require("./close-flush");
const { createDocumentMenuController } = require("./document-menu");

// The renderer answers app-will-close here once it has flushed. Registered at
// module scope, once, because ipcMain listeners outlive any one window.
let _closeReadyCb = null;
let _closeCancelCb = null;
function currentCloseSender(event) {
  return mainWindow && !mainWindow.isDestroyed() && event.sender === mainWindow.webContents
    && event.senderFrame === mainWindow.webContents.mainFrame && isAppUrl(event.senderFrame.url);
}
ipcMain.on("app-close-ready", (event, requestId) => {
  if (currentCloseSender(event) && _closeReadyCb) _closeReadyCb(requestId);
});
ipcMain.on("app-close-cancel", (event, requestId) => {
  if (currentCloseSender(event) && _closeCancelCb) _closeCancelCb(requestId);
});

// Electron answers an uncaught exception in the main process with a modal
// dialog containing a raw stack trace. That is alarming on its own, and it is
// blocking: one thrown during quitAndInstall keeps the app alive, so Squirrel
// waits on a process that never exits and the update silently never lands.
// Log it and stay up instead.
//
// The write is wrapped because this handler exists partly to survive a console
// that is failing: logging an EPIPE to a broken stdout throws another one and
// takes the process down anyway.
//
// The same failures are also appended to userData/markie-crash.log, because a
// console line in a packaged app is a console line nobody will ever read. The
// Help menu reveals that file so a bug report can carry it.
let _crashLog = null;
function crashLog() {
  if (!_crashLog) {
    try {
      _crashLog = createCrashLog({ dir: app.getPath("userData") });
    } catch {
      // No userData yet (or no disk). Keep the same shape so callers never
      // have to check whether logging is available.
      _crashLog = { log: () => false, ensure: () => "", path: "" };
    }
  }
  return _crashLog;
}

// Snapshots live under userData, which is only a real path once the app is
// ready — same lazy shape as the crash log above.
// The crash journal, same lazy shape: userData is only a real path once the
// app is ready.
let _drafts = null;
function drafts() {
  if (!_drafts) {
    const { createDrafts } = require("./drafts");
    _drafts = createDrafts({ dir: app.getPath("userData") });
  }
  return _drafts;
}

// File history. Backed by the same userData/snapshots directory the 0.4.x
// snapshot store used, so every existing snapshot is already the oldest
// version of its document and nothing has to migrate.
let _history = null;
function history() {
  if (!_history) {
    try {
      _history = createHistory({ dir: app.getPath("userData") });
    } catch {
      // No userData: keep the shape so callers never branch on availability.
      _history = {
        capture: () => ({ skipped: "unavailable" }),
        captureExternal: () => ({ skipped: "unavailable" }),
        noteAgentWrite: () => ({ skipped: "unavailable" }),
        head: () => null,
        name: () => ({ ok: false, error: "Version history is unavailable." }),
        nameCurrent: () => ({ ok: false, error: "Version history is unavailable." }),
        list: () => [],
        read: () => null,
        has: () => false,
        root: "",
      };
    }
  }
  return _history;
}

// Markie's own records about a document (userData/doc-meta/<slug>/): local
// comments now, branches and block versions later. See electron/doc-meta.js.
let _docMeta = null;
function docMeta() {
  if (!_docMeta) {
    const { createDocMeta } = require("./doc-meta");
    _docMeta = createDocMeta({ dir: app.getPath("userData") });
  }
  return _docMeta;
}

// Carry a document's records along when Markie renames or moves it, a file or
// a whole folder. A record that cannot move stays where it was, still naming
// its old path, and is never deleted.
function docMetaMoved(from, to) {
  try { docMeta().move(from, to); } catch (err) { logCrash("doc-meta-move-failed", err); }
}

// Comments on local documents. The anchor module is ESM shared with the
// renderer, so it arrives through a dynamic import the first time it is used.
let _localComments = null;
function localComments() {
  if (!_localComments) {
    _localComments = import("./text-anchor.mjs").then((anchors) => {
      const { createLocalComments } = require("./local-comments");
      return createLocalComments({
        store: docMeta(),
        anchors,
        changed: (filePath) => {
          if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send("local-comments-changed", { path: filePath });
        },
      });
    });
    _localComments.catch(() => { _localComments = null; });
  }
  return _localComments;
}

// Super-nightly features are on in the private build, in a dev run, and in
// the local Markie Preview build (so a packaged build can prove them before
// they ship), and refused everywhere else. The renderer gate is
// src/lib/nightly.ts; preload learns about the preview build from
// --markie-desktop-preview below.
function nightlyEnabledInMain() {
  return !!privateReleaseConfig || !app.isPackaged || isDesktopPreview;
}

function localCommentsEnabled() {
  return nightlyEnabledInMain();
}

// Copy what is on disk before replacing it. Never allowed to fail a save: a
// missing snapshot is a smaller loss than a save that did not happen.
function snapshotBeforeWrite(filePath, nextContent) {
  try {
    const res = history().capture(filePath, nextContent, { author: "user" });
    if (res && res.skipped === "write-failed") {
      logCrash("snapshot-failed", res.error);
    }
  } catch (err) {
    logCrash("snapshot-failed", err);
  }
}

// Crash and error reports to Little Friend (electron/crash-reporting.js).
// Everything a report says about the build comes from main, never from the
// renderer: a crashing renderer is the least trustworthy narrator of what
// build it is. Lazy, like the crash log: userData is only real once the app
// is ready, and a failure before then still reaches the log.
const OS_NAMES = { darwin: "macOS", win32: "Windows", linux: "Linux" };
function crashReportContext() {
  const version = app.getVersion();
  const userData = app.getPath("userData");
  const environment = !app.isPackaged || isDesktopPreview
    ? "development"
    : privateReleaseConfig
      ? "nightly"
      : readChannelPrefs(userData).optedIn ? "early" : "stable";
  return {
    release: version,
    environment,
    os: { darwin: "macos", win32: "windows", linux: "linux" }[process.platform] ?? "other",
    arch: process.arch,
    home: app.getPath("home"),
    // In a dev build the app is the repo folder; packaged, it is app.asar.
    roots: [app.getAppPath()],
    // Dev builds, previews and CI runs are test traffic: Little Friend shows
    // them in the install check and keeps them out of every report.
    test: environment === "development" || !!process.env.CI || process.env.MARKIE_CRASH_TEST === "1",
    userAgent: `Markie/${version} (${OS_NAMES[process.platform] ?? process.platform})`,
    // Little Friend has an app platform for macOS only. Windows and Linux
    // builds send no app block; the project's any-origin rule admits them.
    app: process.platform === "darwin" ? { i: "com.zvn.markie", p: "macos", d: "desktop", v: version } : null,
  };
}

let _crashReporter = null;
function crashReporterInstance() {
  if (!_crashReporter) {
    _crashReporter = createCrashReporter({ dir: app.getPath("userData"), context: crashReportContext });
  }
  return _crashReporter;
}

// Sent only when it is a crash or an uncaught error and the user has not
// turned reports off. Never allowed to throw.
const _earlyCrashes = [];
function uploadCrash(kind, detail) {
  try {
    if (!app.isReady()) {
      // userData may not be final yet. A main-process failure this early is
      // kept and reported once the app is ready.
      if (_earlyCrashes.length < 10) _earlyCrashes.push([kind, detail]);
      return;
    }
    crashReporterInstance().capture(kind, detail);
  } catch {
    // Never let the reporter become the crash.
  }
}

// At launch: report a native main-process crash the last session left behind,
// take any failure from before ready, and send what the outbox holds. Late
// enough not to compete with the first window.
function startCrashReports() {
  try {
    const reporter = crashReporterInstance();
    let dumpsDir;
    try { dumpsDir = app.getPath("crashDumps"); } catch { dumpsDir = undefined; }
    reporter.startSession({ dumpsDir, version: app.getVersion() });
    for (const [kind, detail] of _earlyCrashes.splice(0)) reporter.capture(kind, detail);
    setTimeout(() => { void reporter.flush(); }, 5000).unref?.();
  } catch {
    // Reporting is never worth a broken launch.
  }
}

function logCrash(kind, detail) {
  // Writing a dead console's EPIPE back to that console only queues the next
  // one (electron/stdio-guard.js).
  if (!isBrokenPipeError(detail)) {
    try {
      console.error(`${kind}:`, detail);
    } catch {
      // The thing we would report it to is the thing that broke.
    }
  }
  try {
    crashLog().log(kind, detail);
  } catch {
    // Logging a crash must never be the thing that causes the next one.
  }
  uploadCrash(kind, detail);
}

guardStdio();

for (const signal of ["uncaughtException", "unhandledRejection"]) {
  process.on(signal, (error) => {
    logCrash(signal, error);
  });
}

// A dead GPU/utility/pepper child is the usual prelude to a renderer that
// stops painting. Recording it is the difference between "Markie froze" and a
// reproducible report.
app.on("child-process-gone", (_event, details) => {
  logCrash("child-process-gone", details);
});

const {
  OPENABLE,
  findDeepLinkArg,
  findOpenableLaunchFile,
  markdownDefaultHandlerUnavailable,
  supportsMarkdownDefaultHandler,
} = require("./desktop-intents");

const isDev = !privateReleaseConfig && !isDesktopPreview && process.env.NODE_ENV === "development";

// Must run before app ready: gives app:// a real (standard, secure) origin
// so the renderer gets persistent localStorage/IndexedDB in production.
protocol.registerSchemesAsPrivileged([
  {
    scheme: "app",
    // codeCache lets V8 keep compiled bytecode for app:// scripts between
    // launches, which is where a static renderer spends its startup.
    privileges: { standard: true, secure: true, supportFetchAPI: true, codeCache: true },
  },
  // Pictures that live next to the document. Standard so the URL parses
  // predictably; secure so it is not mixed content on the app:// origin.
  // Deliberately not fetch-enabled: a document displays these, it never reads
  // them, and there is no reason to hand script a way to pull bytes out.
  {
    scheme: ASSET_SCHEME,
    privileges: { standard: true, secure: true, supportFetchAPI: false },
  },
]);

// Native crash dumps, kept on the machine. A minidump holds memory, so it is
// never uploaded: uploadToServer stays false, and the dumps live next to the
// crash log so a bug report can include both. The next launch reports only
// that a main-process crash happened (startCrashReports). Must run before
// app ready.
try {
  crashReporter.start({ submitURL: "", uploadToServer: false });
} catch (err) {
  logCrash("crash-reporter-start-failed", err);
}

let mainWindow;
const documentMenu = createDocumentMenuController({
  getWindow: () => mainWindow,
  getMenu: () => Menu.getApplicationMenu(),
  sendCommand: (command) => { if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send("document-command", command); },
  canUseLegacy: (id) => id !== REVERT_MENU_ID || (!!currentDocPath && history().has(currentDocPath)),
});
// Every document the workspace opens (dialog, Finder, drop, Browse) is a
// recent file, whatever its format. Classic Markdown/text opens are tracked by
// the renderer through registry-track; this is the same promise for the rest.
function noteOpenedDocument(target) {
  try { registry.trackOpened(target, path.basename(target)); } catch { /* registry unavailable */ }
  try { app.addRecentDocument(target); } catch { /* not every platform keeps a list */ }
  mdIndexAdded(target);
  if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send("library-changed");
}
const documentFiles = createDocumentFileService({ dialog, getWindow: () => mainWindow, onGranted: noteOpenedDocument });
// Pictures beside an open .wd, served to its preview frame one folder at a
// time (electron/darkmown-preview.js). Scopes die with the window's renderer.
const darkmownPictureScopes = createDarkmownPictureScopes();
let pendingNativeDocumentError = null;
let nativeDocumentQueued = false;
let rendererReady = false;
// Set once the user has asked to quit. The close interception below prevents
// the window close that a quit performs, and a prevented close cancels the
// quit outright, so the flusher has to ask for it again afterwards.
let quitRequested = false;
let pendingFilePath = null;
// markie:// deep link that arrived before the renderer was ready to receive it
let pendingDeepLink = null;
// A Google sign-in hand-back that arrived while a private build was locked.
let pendingAuthLink = null;

// OS paths never cross the renderer boundary: it receives only a notification,
// then claims a bounded opaque file grant through document-files:take-initial.
function queueNativeDocumentOpen(filePath, options = {}) {
  if (!privateRelease.authorized()) return false;
  const result = options.dropOwner === undefined
    ? documentFiles.queueOsFile(filePath, options)
    : documentFiles.queueDroppedFile(options.dropOwner, filePath);
  if (!result.ok) pendingNativeDocumentError = result;
  else if (!result.value) return false;
  nativeDocumentQueued = true;
  if (mainWindow && !mainWindow.isDestroyed()) {
    if (rendererReady) mainWindow.webContents.send("document-file-opened");
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show(); mainWindow.focus();
  } else if (app.isReady()) createWindow();
  return true;
}

// Deliver a markie:// deep link to the renderer, or queue it if the window
// isn't ready yet (cold start from the OAuth browser hand-off). Always raises
// the window so the user lands back in Markie focused.
function deliverDeepLink(link) {
  if (isDesktopPreview) return;
  // A locked private build still takes the Google sign-in hand-back, or the
  // sign-in that unlocks it could never finish. Nothing else gets through.
  if (!privateRelease.authorized()) {
    if (!isAuthDeepLink(link)) return;
    // Locked, the document shell never mounts, so rendererReady stays false
    // (a lock also reloads the window) and the queue below would hold this
    // forever. Keep it for the gate to collect when it mounts, and also send
    // it now in case the gate is already listening. The nonce is single-use,
    // so whichever copy arrives second is refused.
    pendingAuthLink = link;
    if (mainWindow && !mainWindow.isDestroyed()) {
      if (!mainWindow.webContents.isLoading()) mainWindow.webContents.send("deep-link", link);
      if (mainWindow.isMinimized()) mainWindow.restore();
      mainWindow.show();
    } else if (app.isReady()) createWindow();
    return;
  }
  const kind = classifyDeepLink(link);
  if (kind === "ignore") return;
  // A public link: fetch it with the token the link carries and open a copy
  // locally, no account needed.
  if (kind === "shared-token") {
    void openSharedFromDeepLink(link).catch((err) => {
      logCrash("deep-link-shared-failed", err);
      showDeepLinkFailure();
    });
    return;
  }
  // A document shared with this account. The link carries no token: the app
  // fetches it with the signed-in user's own credentials, so it lands in their
  // Library synced and live rather than as a detached copy.
  if (kind === "cloud-doc") {
    // An async failure here used to vanish: the link opened nothing and said
    // nothing, which reads exactly like the app ignoring the click.
    void openCloudDocFromDeepLink(link).catch((err) => {
      logCrash("deep-link-cloud-doc-failed", err);
      showDeepLinkFailure();
    });
    return;
  }
  if (rendererReady && mainWindow && !mainWindow.isDestroyed()) {
    mainWindow.webContents.send("deep-link", link);
  } else {
    pendingDeepLink = link;
    if (!mainWindow && app.isReady()) createWindow();
  }
  if (mainWindow && !mainWindow.isDestroyed()) {
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
  }
}

// One place to tell the user a link didn't open, so a thrown deep-link handler
// looks like a failure instead of like nothing happening.
function showDeepLinkFailure() {
  if (mainWindow && !mainWindow.isDestroyed()) {
    dialog.showMessageBox(mainWindow, {
      type: "warning",
      message: "Couldn't open that link",
      detail: "Markie hit an unexpected error opening the document. Try the link again, or open the file directly.",
    });
  }
}

// Save a shared doc to ~/Downloads with a collision-safe markdown name.
function downloadsUniquePath(name) {
  let safe = path.basename(String(name || "")).replace(/[\\/:]/g, "_").trim() || "Shared document";
  safe = withSafeDocExtension(safe);
  const dir = app.getPath("downloads");
  const ext = path.extname(safe);
  const stem = path.basename(safe, ext);
  let candidate = path.join(dir, safe);
  let i = 2;
  // Bounded: an unwritable or pathological Downloads folder must not turn one
  // shared-link click into an unbounded synchronous existsSync loop.
  while (fs.existsSync(candidate) && i <= 200) {
    candidate = path.join(dir, `${stem} (${i})${ext}`);
    i++;
  }
  if (fs.existsSync(candidate)) {
    candidate = path.join(dir, `${stem} (${Date.now().toString(36)})${ext}`);
  }
  return candidate;
}

// Pull a filename out of a Content-Disposition header, if present.
function filenameFromDisposition(cd) {
  if (!cd) return null;
  const star = cd.match(/filename\*=UTF-8''([^;]+)/i);
  if (star) {
    try { return path.basename(decodeURIComponent(star[1])); } catch { /* fall through */ }
  }
  const plain = cd.match(/filename="?([^";]+)"?/i);
  return plain ? path.basename(plain[1].trim()) : null;
}

// The packaging gate launches the packed app to check the renderer loads. It
// reads the window title to decide, so a document restored by macOS at launch
// would rename the window out from under it. In that mode the app opens empty.
const preflightMode = process.env.MARKIE_PREFLIGHT === "1";

// Open a markdown file that already exists on disk in the editor window,
// creating/showing the window and bridging cold start via pendingFilePath.
// Answers whether the file was opened or queued to open, so a caller that
// reports success to the user (a shared document's one-click open) can tell
// them when nothing happened.
function openLocalFile(filePath) {
  if (!privateRelease.authorized()) return false;
  // macOS reopens the last document by sending open-file at launch, which is
  // the path that renamed the window during the packaging gate.
  if (preflightMode) return false;
  if (documentsWorkspaceActive() && queueNativeDocumentOpen(filePath, { includeClassic: true })) return true;
  // Darkmown, JSON and the rest of the native formats are not classic text:
  // readFilePayload would refuse them. They open through the same opaque queue
  // as a Finder double-click (see the open-file handler).
  if (!OPENABLE.test(filePath) && queueNativeDocumentOpen(filePath)) return true;
  let opened = true;
  if (rendererReady && mainWindow && !mainWindow.isDestroyed()) {
    const payload = readFilePayload(filePath, { grant: true });
    if (payload) mainWindow.webContents.send("file-opened", payload);
    else opened = false;
  } else {
    pendingFilePath = filePath;
    if (!mainWindow && app.isReady()) createWindow();
  }
  if (mainWindow && !mainWindow.isDestroyed()) {
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
  }
  return opened;
}

// markie://open?token=…&src=… — fetch the shared doc from its public link (the
// token is the authorization, no account needed), save it to ~/Downloads, and
// open it. Waits for app-ready on a cold start.
//
// SECURITY: the link's `src` is never a fetch target on its own say-so. A
// trusted server (Settings > Servers) is used as-is; anything else that is not
// a public https origin falls back to production; and a public https origin
// the user has not added is asked about first, then fetched anonymously.
// Opening a document from it does not add it (electron/share-open.js).
async function openSharedFromDeepLink(link) {
  if (!app.isReady()) {
    app.whenReady().then(() => openSharedFromDeepLink(link));
    return;
  }
  if (!mainWindow) createWindow();
  if (mainWindow && !mainWindow.isDestroyed()) {
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
  }
  try {
    const result = await fetchSharedDoc(link, {
      allowDev: isDev,
      // A private build talks to its one server only (see serverStore).
      trustedOnly: !!privateReleaseConfig,
      confirm: confirmUntrustedShare,
      // A trusted server is fetched the way it always was; an unknown one
      // goes through Node's fetch, which has no cookie jar to send from.
      // Either way the request carries share-open's timeout and size cap.
      fetchImpl: (target, init, { anonymous }) => (anonymous ? fetch(target, init) : net.fetch(target, init)),
    });
    if (result.status !== "ok") return;
    const name = filenameFromDisposition(result.disposition) || "Shared document.md";
    const dest = downloadsUniquePath(name);
    writeFileAtomic(dest, result.content);
    openLocalFile(dest);
  } catch (err) {
    console.error("markie://open failed:", err);
    if (mainWindow && !mainWindow.isDestroyed()) {
      dialog.showMessageBox(mainWindow, {
        type: "warning",
        message: "Couldn't open the shared document",
        detail: "The link may have expired, or you're offline. Try opening it again from the email.",
      });
    }
  }
}

// The question for a link from a server the user never added. Asked by main,
// in a native dialog, so nothing in the renderer can answer it for them.
async function confirmUntrustedShare({ host }) {
  if (!mainWindow || mainWindow.isDestroyed()) return false;
  const { response } = await dialog.showMessageBox(mainWindow, {
    type: "question",
    buttons: ["Open", "Cancel"],
    defaultId: 0,
    cancelId: 1,
    message: `Open a document from ${host}?`,
    detail:
      "This server isn't in your Markie servers. Markie will download a copy without signing in. To work on this server, add it in Settings > Servers.",
  });
  return response === 0;
}

// Pull a cloud document this account may read into Downloads under its own
// name, track it, grant it, and answer its path. Shared by the markie://doc
// deep link and a document link clicked inside another document.
async function landCloudDoc(cloudId, server) {
  const res = await sync.pull(cloudId, downloadsUniquePath("Shared document.md"), server);
  if (!res || res.error) return { error: res && res.error ? res.error : "pull failed" };
  // pull() writes under a placeholder name because the real one only comes back
  // with the document. Rename before opening so the Library shows what the
  // sender called it, not "Shared document".
  let finalPath = res.path;
  if (res.name) {
    const preferred = downloadsUniquePath(res.name);
    try {
      fs.renameSync(res.path, preferred);
      registry.movePath(res.path, preferred);
      finalPath = preferred;
    } catch { /* keep the placeholder name rather than lose the file */ }
  }
  fileGrants.grantFile(finalPath);
  return { path: finalPath };
}

// markie://doc?id=… — open a document that is shared with the signed-in
// account. The link carries no credential of its own, so a stranger who gets
// hold of it opens nothing: the fetch uses this app's own session, and the
// server decides whether this account may read that document.
//
// On a cold start the link usually arrives before the renderer has handed the
// sync engine its token, so "not signed in" is the normal first answer rather
// than the truth. Wait for the renderer to sign in before believing it.
async function openCloudDocFromDeepLink(link) {
  if (!app.isReady()) {
    app.whenReady().then(() => openCloudDocFromDeepLink(link));
    return;
  }
  const cloudId = cloudDocId(link);
  if (!cloudId) return;
  // The link's src only ever picks between servers already on the trusted
  // list; anything else means the primary server, as it always did. The
  // session used is this app's own for that server.
  const server = docLinkServer(sourceHint(link));
  if (!mainWindow) createWindow();
  if (mainWindow && !mainWindow.isDestroyed()) {
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
  }

  const signedIn = await waitForSignIn(15000, server);
  if (!signedIn) {
    if (mainWindow && !mainWindow.isDestroyed()) {
      dialog.showMessageBox(mainWindow, {
        type: "info",
        message: "Sign in to open this document",
        detail: "This document was shared with your Markie account. Sign in, then open the link from your email again.",
      });
    }
    return;
  }

  const landedDoc = await landCloudDoc(cloudId, server);
  if (landedDoc.error) {
    if (mainWindow && !mainWindow.isDestroyed()) {
      dialog.showMessageBox(mainWindow, {
        type: "warning",
        message: "Couldn't open the shared document",
        detail: "It may have been unshared, or you're signed in with a different account than it was shared with.",
      });
    }
    return;
  }
  openLocalFile(landedDoc.path);
}

// A markie://doc link's src, as a trusted origin, or undefined for the primary.
function docLinkServer(src) {
  if (!src) return undefined;
  try {
    const origin = new URL(/^https?:\/\//i.test(src) ? src : `https://${src}`).origin;
    return isAllowedServerOrigin(origin, { allowDev: isDev }) ? canonicalCloudOrigin(origin) : undefined;
  } catch {
    return undefined;
  }
}

// Resolve once the renderer has configured the sync engine with a session, or
// give up so the caller can say something useful instead of hanging.
function waitForSignIn(timeoutMs, server) {
  const ready = () => (server ? sync.isConfigured(server) : sync.isConfigured(sync.primary()));
  return new Promise((resolve) => {
    if (ready()) return resolve(true);
    const started = Date.now();
    const timer = setInterval(() => {
      if (ready()) {
        clearInterval(timer);
        resolve(true);
      } else if (Date.now() - started >= timeoutMs) {
        clearInterval(timer);
        resolve(false);
      }
    }, 250);
  });
}

// What Markie last saw on disk for a path, so a save or a watcher poll can
// tell "nothing moved underneath me" from "something rewrote this file while
// it was open" (electron/disk-memory.js). Records of Markie's own writes say
// so, which is what lets a file it wrote past the cap stay its own.
const diskMemory = createDiskMemory();

// ── Watching the open document ──
// Markie already knew a file had changed underneath the user, but only at the
// moment they pressed save — after they had been typing into a stale document
// for however long, with nothing left but "discard theirs" or "discard yours".
//
// Polling via fs.watchFile rather than fs.watch: editors and agents routinely
// save by writing a temp file and renaming it over the original (Markie's own
// atomic writes included), which severs an inode-based watch silently. Polling
// survives that, and the interval is irrelevant for a single open document.
let watchedPath = null;
const WATCH_INTERVAL_MS = 1000;

function stopWatchingOpenFile() {
  if (!watchedPath) return;
  try {
    fs.unwatchFile(watchedPath);
  } catch {
    // Already gone; nothing to detach.
  }
  watchedPath = null;
}

function watchOpenFile(filePath) {
  if (watchedPath === filePath) return;
  stopWatchingOpenFile();
  if (!filePath) return;
  watchedPath = filePath;
  try {
    fs.watchFile(filePath, { interval: WATCH_INTERVAL_MS }, () => {
      // stat changing is only a hint. changedSince compares content hashes
      // (and, over the cap, the stat of Markie's own write), so a touch, a
      // no-op rewrite, or Markie's own save does not interrupt the user with
      // a conflict that does not exist.
      const changed = diskMemory.changedSince(filePath);
      if (changed === null) return;
      // Somebody else's write is a version too. Recording it here is what puts
      // an agent's edit of the open document into the history list; the store
      // dedupes, so the user's own save over it does not record it twice. A
      // file that outgrew the cap is not read, so it is not recorded either.
      if (!changed.tooLarge) {
        try {
          history().captureExternal(filePath);
        } catch {
          // A missing version is a smaller loss than a missed change notice.
        }
      }
      if (mainWindow && !mainWindow.isDestroyed()) {
        mainWindow.webContents.send("file-changed-on-disk", { path: filePath, ...changed });
      }
    });
  } catch {
    // Watching is an improvement, not a requirement: the save-time check still
    // catches the same conflict later.
    watchedPath = null;
  }
}

// The document the window is showing. Main already learns this on every path
// that opens or saves a file; keeping it lets the File menu know which folder
// of snapshots "Revert to Snapshot…" is about, and whether there are any.
const REVERT_MENU_ID = "revert-to-snapshot";
let currentDocPath = null;

function setCurrentDoc(filePath) {
  currentDocPath = filePath || null;
  // One owner for the watcher: every open and save path already lands here,
  // so Save As and Fork re-aim it with no renderer involvement.
  watchOpenFile(currentDocPath);
  refreshRevertMenuItem();
}

function refreshRevertMenuItem() {
  try {
    documentMenu.refresh();
  } catch {
    // A menu that stays enabled is a dialog that explains itself instead.
  }
}

// Every way a file reaches the renderer ends here, so this is where its size
// is settled (electron/doc-tiers.js). A file over the cap comes back as a
// refusal the renderer shows instead of a document; a large one comes back
// flagged so the renderer opens it in Source view and skips the rich pipeline.
// A large document is registered from here as well: the renderer used to send
// the whole text back over IPC just so the registry could hash it, and for a
// file this size that copy is worth skipping.
function readFilePayload(filePath, { grant = false } = {}) {
  if (!privateRelease.authorized()) return null;
  try {
    const access = grant ? fileGrants.grantFile(filePath) : fileGrants.canRead(filePath);
    if (!access.ok) return null;
    const name = path.basename(access.path);
    if (hasUtf16Bom(access.path)) {
      queueNativeDocumentOpen(access.path, { includeClassic: true });
      return null;
    }
    const doc = docTiers.readDocumentTiered(access.path);
    if (doc.tooLarge) {
      return { tooLarge: true, size: doc.size, name, path: access.path };
    }
    if (needsBytePreservingText(name, doc.content)) {
      queueNativeDocumentOpen(access.path, { includeClassic: true });
      return null;
    }
    diskMemory.remember(access.path, doc.content);
    setCurrentDoc(access.path);
    if (doc.large) {
      try {
        registry.track(access.path, name, doc.content);
      } catch {
        // The registry row is a convenience; the document still opens.
      }
    }
    return {
      name,
      content: doc.content,
      path: access.path,
      size: doc.size,
      large: doc.large,
    };
  } catch {
    return null;
  }
}

// File passed as a CLI argument (dev runs, Windows/Linux double-click)
const argFile = preflightMode || !privateRelease.authorized() ? null : findOpenableLaunchFile(process.argv.slice(1));
if (argFile) pendingFilePath = argFile;
else if (!preflightMode && privateRelease.authorized()) { const nativeFile = findNativeDocumentLaunchFile(process.argv.slice(1)); if (nativeFile) queueNativeDocumentOpen(nativeFile); }

// markie:// deep link passed as a CLI argument (Windows/Linux cold start)
const argDeepLink = isDesktopPreview ? null : findDeepLinkArg(process.argv.slice(1));
if (argDeepLink) pendingDeepLink = argDeepLink;

// The renderer's own document: app://markie/... in production, the Next dev
// server in development.
function isAppUrl(target) {
  const value = String(target || "");
  if (value.startsWith("app://markie/")) return true;
  if (!isDev) return false;
  const devUrl = process.env.MARKIE_DEV_URL || "http://localhost:3000";
  // Origin, not prefix: "http://localhost:3000.evil.test/" starts with the dev
  // URL but is a different site entirely.
  try {
    return new URL(value).origin === new URL(devUrl).origin;
  } catch {
    return false;
  }
}
function documentsWorkspaceActive() {
  try {
    const params = new URL(mainWindow.webContents.getURL()).searchParams;
    return params.get("workspace") === "1" && params.get("classic") !== "1" && !(isDev && params.get("documents") === "1");
  } catch { return false; }
}

function createWindow() {
  documentMenu.reset();
  mainWindow = new BrowserWindow({
    width: 1280,
    height: 820,
    minWidth: 600,
    minHeight: 400,
    show: false,
    // macOS only: on Windows/Linux `hiddenInset` leaves the app with no usable
    // title bar and `trafficLightPosition` has nothing to position.
    ...(process.platform === "darwin"
      ? { titleBarStyle: "hiddenInset", trafficLightPosition: { x: 14, y: 14 } }
      : {}),
    // Linux only: macOS and Windows take the icon from the bundle. An AppImage
    // window otherwise shows a generic icon until its desktop entry matches.
    ...(process.platform === "linux" && linuxWindowIcon() ? { icon: linuxWindowIcon() } : {}),
    backgroundColor: "#09090b",
    webPreferences: {
      preload: path.join(__dirname, "preload.js"),
      contextIsolation: true,
      nodeIntegration: false,
      additionalArguments: [
        ...(privateReleaseConfig ? ["--markie-private-release"] : []),
        ...(isDesktopPreview ? ["--markie-desktop-preview"] : []),
      ],
    },
  });
  const nativeDocumentOwner = mainWindow.webContents.id;
  mainWindow.webContents.once("destroyed", () => { documentFiles.releaseOwner(nativeDocumentOwner); documentMenu.reset(); closeLiveDocsProjectNow(); });
  mainWindow.webContents.on("render-process-gone", () => { documentFiles.releaseOwner(nativeDocumentOwner); documentMenu.reset(); stopLiveDocsPreviewNow(); closeLiveDocsProjectNow(); });
  mainWindow.webContents.on("did-start-navigation", (_event, _url, isInPlace, isMainFrame) => { if (isMainFrame && !isInPlace) { documentFiles.releaseOwner(nativeDocumentOwner); documentMenu.reset(); stopLiveDocsPreviewNow(); closeLiveDocsProjectNow(); } });

  // Escape from a focused provider iframe cannot bubble to the host document.
  // Forward only dismissal over the existing private command channel; leave
  // the original key and fullscreen/menu behavior untouched.
  const mediaContents = mainWindow.webContents;
  mediaContents.on("before-input-event", (_event, input) => {
    if (input.type === "keyDown" && input.key === "Escape" && !input.isComposing
      && !mediaContents.isDestroyed() && isAppUrl(mediaContents.getURL())) {
      mediaContents.send("document-command", "dismiss-media-viewer");
    }
  });

  mainWindow.once("ready-to-show", () => {
    // E2E drivers keep the window hidden so runs don't steal focus
    if (process.env.MARKIE_E2E === "1") return;
    if (preflightMode) mainWindow?.showInactive();
    else mainWindow?.show();
  });

  // Browse: re-scan the markdown index on window focus.
  //
  // This used to run every 20 seconds for the rest of the session once Browse
  // had been opened once — a full walk of the home directory each time, and
  // every save dialog blurs and refocuses the window. Now it needs the panel to
  // have actually asked for an index this session, and it waits five minutes
  // between walks.
  mainWindow.on("focus", () => {
    if (!privateRelease.authorized()) return;
    if (!_mdScanRequested) return;
    const now = Date.now();
    if (now - _mdLastScanAt < MD_RESCAN_INTERVAL_MS) return;
    if (mdindex.getCached()) mdRescanAndNotify();
  });

  // A renderer that died takes the whole document view with it and leaves a
  // white window. Say so, and offer the one action that fixes it.
  mainWindow.webContents.on("render-process-gone", (_event, details) => {
    logCrash("render-process-gone", details);
    if (details?.reason === "clean-exit") return;
    const target = mainWindow;
    if (!target || target.isDestroyed()) return;
    dialog
      .showMessageBox(target, {
        type: "error",
        buttons: ["Reload", "Quit"],
        defaultId: 0,
        cancelId: 0,
        message: "Markie stopped responding and had to restart its editor.",
        detail:
          "Unsaved changes in the open document may be lost. Reloading gets you back to the last saved version.",
      })
      .then(({ response }) => {
        if (response === 1) {
          app.quit();
          return;
        }
        if (target && !target.isDestroyed()) target.reload();
      })
      .catch((err) => logCrash("render-process-gone-dialog-failed", err));
  });

  mainWindow.on("unresponsive", () => {
    logCrash("window-unresponsive", "main window stopped responding");
  });

  // A Darkmown preview is a srcdoc frame, and it is only ever replaced by new
  // srcdoc. A link it shows leaves through darkmown-preview-open-link; a
  // navigation inside the frame would put an arbitrary page inside Markie.
  // The frame's sandbox and markup already rule that out; this is the wall
  // that holds if either ever slips.
  const srcdocGuard = createSrcdocNavigationGuard();
  const topFrame = mainWindow.webContents;
  mainWindow.webContents.on("will-frame-navigate", (event) => {
    let frameUrl = null, frameId = null, parentIsTop = false;
    try {
      frameUrl = event.frame ? event.frame.url : null;
      frameId = event.frame ? event.frame.frameTreeNodeId : null;
      const parent = event.frame ? event.frame.parent : null;
      parentIsTop = Boolean(parent && parent.frameTreeNodeId === topFrame.mainFrame.frameTreeNodeId);
    } catch { /* the frame is already gone */ }
    if (srcdocGuard.blocks({ isMainFrame: event.isMainFrame, isSameDocument: event.isSameDocument, frameUrl, url: event.url, frameId, parentIsTop })) event.preventDefault();
  });
  mainWindow.webContents.on("did-start-navigation", (_event, _url, isInPlace, isMainFrame) => { if (isMainFrame && !isInPlace) srcdocGuard.reset(); });
  const pictureOwner = mainWindow.webContents.id;
  const releasePictureScopes = () => darkmownPictureScopes.releaseOwner(pictureOwner);
  mainWindow.webContents.once("destroyed", releasePictureScopes);
  mainWindow.webContents.on("render-process-gone", releasePictureScopes);
  mainWindow.webContents.on("did-start-navigation", (_event, _url, isInPlace, isMainFrame) => { if (isMainFrame && !isInPlace) releasePictureScopes(); });

  // Nothing in Markie opens a second Electron window. A target=_blank in
  // rendered markdown should reach the user's browser, not a chrome-less window
  // with no way back.
  mainWindow.webContents.setWindowOpenHandler(({ url: target }) => {
    const webTarget = externalWebTarget(target);
    if (webTarget) {
      try { shell.openExternal(webTarget).catch(() => logCrash("open-external-failed", "Could not open the external browser.")); }
      catch { logCrash("open-external-failed", "Could not open the external browser."); }
    }
    return { action: "deny" };
  });

  // The renderer's own origin is the app. A link that would navigate the whole
  // window away from it replaces Markie with a web page and strips the preload
  // bridge; send it to the browser instead.
  mainWindow.webContents.on("will-navigate", (event, target) => {
    if (isAppUrl(target)) return;
    event.preventDefault();
    const webTarget = externalWebTarget(target);
    if (webTarget) {
      try { shell.openExternal(webTarget).catch(() => logCrash("open-external-failed", "Could not open the external browser.")); }
      catch { logCrash("open-external-failed", "Could not open the external browser."); }
    }
  });

  // Closing the window must not throw away a keystroke that has not reached
  // disk yet. Ask the renderer to settle, then destroy; destroy() bypasses the
  // close event, so the handshake always terminates. Cmd+Q goes through the
  // same interception: quit closes the window, this settles once, and
  // window-all-closed then quits as it always did.
  const closeFlusher = createCloseFlusher({
    send: (channel, requestId) => {
      // Spelled out rather than forwarded, so electron/ipc-contract.test.ts can
      // see main.js as the sender of this channel.
      if (channel !== "app-will-close") return;
      if (mainWindow && !mainWindow.isDestroyed()) {
        mainWindow.webContents.send("app-will-close", requestId);
      }
    },
    onReady: (cb) => {
      _closeReadyCb = cb;
    },
    onCancel: (cb) => { _closeCancelCb = cb; },
    onCanceled: () => { quitRequested = false; },
    // Word and private documents now share Markie's original shell. Its URL
    // cannot tell us whether all recovery guards have finished, so a missing
    // acknowledgement keeps the window open instead of discarding edits.
    forceOnTimeout: () => false,
    destroy: () => {
      if (mainWindow && !mainWindow.isDestroyed()) mainWindow.destroy();
    },
    quitting: () => quitRequested,
    quit: () => app.quit(),
  });
  mainWindow.on("close", (event) => {
    // No renderer to ask, or it already answered: let the close happen.
    if (closeFlusher.isSettled() || !rendererReady) return;
    event.preventDefault();
    closeFlusher.requestClose();
  });

  mainWindow.on("closed", () => {
    mainWindow = null;
    documentMenu.reset();
    rendererReady = false;
    _closeReadyCb = null;
    _closeCancelCb = null;
    // never leave orphaned shells behind
    try {
      require("./terminal").killAll();
    } catch {
      // terminal module may not have loaded
    }
    // ...or a dev server nobody can see
    stopLiveDocsPreviewNow();
    // ...or a project watcher with no window to tell
    closeLiveDocsProjectNow();
  });

  if (isDev) {
    mainWindow.loadURL(process.env.MARKIE_DEV_URL || "http://localhost:3000");
    if (process.env.MARKIE_E2E !== "1") {
      mainWindow.webContents.openDevTools({ mode: "detach" });
    }
  } else {
    mainWindow.loadURL(desktopStartUrl({ isPreview: isDesktopPreview }));
  }
}

// Register custom protocol to serve static files with proper MIME types
// The CSP rides on every app:// response itself. setupCSP's webRequest hook
// is a second layer, but whether it sees custom-protocol responses is up to
// Electron, and the policy is the only thing behind the markdown sanitizer.
let appCsp = null;
async function withAppCsp(pending) {
  const response = await pending;
  if (isDev) return response;
  appCsp ??= buildAppCsp(path.join(__dirname, "../out"));
  const headers = new Headers(response.headers);
  // Every trusted server, as the list stands when the document loads.
  headers.set("Content-Security-Policy", withConnectOrigins(appCsp, serverStore.origins()));
  return new Response(response.body, { status: response.status, statusText: response.statusText, headers });
}

function registerProtocol() {
  protocol.handle("app", (request) => withAppCsp(serveAppAsset(request)));
}

function serveAppAsset(request) {
  const requestUrl = new URL(request.url);
  // Remove the host part and decode the path
  let filePath = decodeURIComponent(requestUrl.pathname);

  // Resolve to the out directory
  const outDir = path.join(__dirname, "../out");
  const fullPath = path.join(outDir, filePath);

  // SECURITY: never serve outside the bundled out/ dir even if the path
  // contains traversal (defensive — the renderer origin is app:// only).
  const resolvedOut = path.resolve(outDir);
  const resolvedFull = path.resolve(fullPath);
  if (resolvedFull !== resolvedOut && !resolvedFull.startsWith(resolvedOut + path.sep)) {
    return new Response("Forbidden", { status: 403 });
  }

  // Vite emits one index.html plus hashed assets, so the only path that
  // needs help is the origin root. Anything else that is missing is a build
  // bug, and a 404 says so where a guessed file would hide it.
  if (fs.existsSync(fullPath) && fs.statSync(fullPath).isDirectory()) {
    return net.fetch(url.pathToFileURL(path.join(fullPath, "index.html")).toString());
  }
  if (!fs.existsSync(fullPath)) {
    return new Response("Not Found", { status: 404 });
  }

  return net.fetch(url.pathToFileURL(fullPath).toString());
}

const { cloudDocFor } = require("./cloud-doc-for");

// registry.get opens the SQLite database lazily and throws when the driver
// failed to load. A picture request is not the place to surface that: it
// reads the same as any other file this session cannot show, so it is caught
// here the same way every other registry caller in this file swallows a
// driver failure rather than crashing the handler.
function cloudDocForPath(docPath, requested) {
  try {
    return cloudDocFor({ docPath, requested, get: registry.get });
  } catch {
    return null;
  }
}

// Serve a picture that lives beside the open document.
//
// The renderer resolves a document's relative image against the document's own
// folder and asks for it here by absolute path. The path is not trusted for
// being in the URL: local-assets.js decides, against the folders the user has
// actually opened documents from plus their workspace roots, with realpath on
// both sides so a symlink cannot climb out. Anything else is 403, including a
// traversal, a file with the wrong extension, and a path that simply is not in
// scope. The exporter answers to the same module, so what you see is what
// travels.
//
// A picture that fails all of that may still exist: the document it belongs
// to can have landed here from the cloud, on a machine that never had the
// file beside it. That fallback runs only after the local answer is a
// refusal, never instead of it.
function registerAssetProtocol() {
  protocol.handle(ASSET_SCHEME, async (request) => {
    if (!privateRelease.authorized()) return new Response("Private release authorization required", { status: 403 });
    // A .wd preview's picture scope: one document's folder, pictures only,
    // and none of the wider rule below (electron/darkmown-preview.js).
    let address;
    try { address = new URL(request.url); } catch { return new Response("Bad request", { status: 400 }); }
    if (darkmownPictureScopes.isScopeHost(address.hostname)) {
      const picture = darkmownPictureScopes.resolve(address.hostname, address.pathname);
      return picture ? serveFileRange(picture.path, picture.mime, request.headers.get("range")) : new Response("Forbidden", { status: 403 });
    }
    let requested;
    try {
      // The path is one percent-encoded segment, so the standard scheme's own
      // leading slash comes off before decoding. Leave it on and an absolute
      // path arrives with two slashes in front of it, which resolves to
      // somewhere real on POSIX and nowhere at all on Windows.
      requested = decodeURIComponent(new URL(request.url).pathname.replace(/^\//, ""));
    } catch {
      return new Response("Bad request", { status: 400 });
    }
    // A standard scheme keeps the leading slash of the path; on Windows the
    // real path starts with a drive letter, so it has to come back off.
    if (process.platform === "win32" && /^\/[a-z]:/i.test(requested)) {
      requested = requested.slice(1);
    }
    if (!path.isAbsolute(requested)) return new Response("Forbidden", { status: 403 });

    // Bounded only by the folders the user has actually opened documents from,
    // their workspace roots, and files they dragged in by hand. Nothing the
    // request itself carries is allowed to widen that: passing the requested
    // file's own directory as a bound makes every path contained in itself,
    // which is a check that passes everything. It did, once, for exactly one
    // test run.
    const requestedMime = localAssets.mediaMimeFor(requested);
    if (!requestedMime) return new Response("Forbidden", { status: 403 });
    const real = localAssets.allowedRealPath(requested, {
      roots: fileGrants.assetRoots(),
      files: fileGrants.grantedFilePaths(),
    });
    // Checked again on the realpath: a symlink must not be able to swap a .png
    // for something else between the two.
    const mime = real ? localAssets.mediaMimeFor(real) : null;
    if (!real || !mime) {
      // Not here, or not allowed here. A document that lives in the cloud
      // may still have this picture on the server, under the reference the
      // text wrote, which the renderer carries along. The document is named
      // by the request, which makes it untrusted like every other part of
      // this URL. All it does is choose which registry row to ask about, and
      // the server decides whether this session may read that document's
      // media.
      const query = new URL(request.url).searchParams;
      const docPath = query.get("doc");
      const cloud = docPath ? cloudDocForPath(docPath, requested) : null;
      if (!cloud) return new Response("Forbidden", { status: 403 });
      // The reference as the markdown wrote it, which is the string the
      // uploader stored it under. Rebuilding one from the resolved path turns
      // "./a.png" into "a.png" and "../img/a.png" into an absolute path, and
      // the server holds nothing under either. The recomputed name stays the
      // fallback for a renderer that sent no ref. Neither is trusted: it only
      // names a picture inside a document this account may already read.
      const sent = query.get("ref");
      const ref = typeof sent === "string" && sent ? sent : cloud.ref;
      // load()/save() do real disk I/O and can reject (a full disk, a
      // permissions problem); a picture this session cannot serve reads the
      // same whether the cause was "not cached" or "couldn't get to disk".
      const cached = await assetCache.get(cloud.cloudId, ref).catch(() => null);
      if (!cached) return new Response("Not found", { status: 404 });
      // requestedMime, not cached.mime: the Content-Type the server sent
      // back is not trusted to decide what this protocol hands the
      // renderer. Only our own extension allow-list gets to say that, the
      // same as it already does for a local file below.
      return serveFileRange(cached.path, requestedMime, request.headers.get("range"));
    }

    // A video needs ranges or it cannot be seeked, and Chromium asks for one
    // the moment you drag the scrubber. Serving the whole file for every range
    // request also means reading a 200 MB clip into memory per seek, so this
    // streams the window that was asked for and nothing else.
    return serveFileRange(real, mime, request.headers.get("range"));
  });
}

// One file, honouring a Range header if there is one. Returns 206 with the
// slice, 200 with the whole file, or 416 when the range cannot be satisfied,
// which is what a media element expects at each of those points.
function serveFileRange(filePath, mime, rangeHeader) {
  let size;
  try {
    size = fs.statSync(filePath).size;
  } catch {
    return new Response("Not found", { status: 404 });
  }

  const headers = {
    "Content-Type": mime,
    "Accept-Ranges": "bytes",
    // The renderer is the only reader and the file is local; caching a stale
    // copy of something the user just edited is the only thing this could buy.
    "Cache-Control": "no-cache",
  };

  const match = /^bytes=(\d*)-(\d*)$/.exec(String(rangeHeader || "").trim());
  if (!match || size === 0) {
    return new Response(streamOf(filePath), {
      status: 200,
      headers: { ...headers, "Content-Length": String(size) },
    });
  }

  // "bytes=-500" means the last 500 bytes, not "from 0 to 500".
  const suffix = match[1] === "";
  let start = suffix ? Math.max(0, size - Number(match[2] || 0)) : Number(match[1]);
  let end = suffix || match[2] === "" ? size - 1 : Number(match[2]);
  if (!Number.isFinite(start) || !Number.isFinite(end) || start > end || start >= size) {
    return new Response("Range not satisfiable", {
      status: 416,
      headers: { "Content-Range": `bytes */${size}` },
    });
  }
  end = Math.min(end, size - 1);

  return new Response(streamOf(filePath, start, end), {
    status: 206,
    headers: {
      ...headers,
      "Content-Range": `bytes ${start}-${end}/${size}`,
      "Content-Length": String(end - start + 1),
    },
  });
}

// A Node read stream as a web ReadableStream, which is what Response wants.
function streamOf(filePath, start, end) {
  const node = fs.createReadStream(filePath, start === undefined ? {} : { start, end });
  return new ReadableStream({
    start(controller) {
      node.on("data", (chunk) => controller.enqueue(new Uint8Array(chunk)));
      node.on("end", () => controller.close());
      node.on("error", (err) => controller.error(err));
    },
    cancel() {
      node.destroy();
    },
  });
}

// Strict CSP for the packaged app:// renderer. A backstop behind the markdown
// sanitizer. Not applied in dev (Next HMR needs a looser policy).
function setupCSP() {
  if (isDev) return;
  const csp = buildAppCsp(path.join(__dirname, "../out"));
  session.defaultSession.webRequest.onHeadersReceived((details, callback) => {
    callback({
      responseHeaders: { ...details.responseHeaders, "Content-Security-Policy": [withConnectOrigins(csp, serverStore.origins())] },
    });
  });
}

// ── IPC ──
// Every channel below goes through handle() instead of ipcMain.handle: a
// handler that throws would otherwise reject the renderer's invoke(), and
// almost no call site has a .catch(). The visible result was a spinner that
// never stopped. Failures now answer `{ error }` (or the `onFailure` shape the
// channel's callers already understand) and land in the crash log.
const baseHandle = createIpcHandler({
  ipcMain,
  onError: (channel, err) => logCrash(`ipc:${channel}`, err),
});
const handle = (channel, fn, options) => baseHandle(channel, async (event, ...args) => {
  if (privateReleaseConfig && (!currentCloseSender(event) || !privateRelease.allows(channel))) return { ok: false, success: false, error: "Private release authorization is required.", code: "private-release-locked" };
  return fn(event, ...args);
}, options);
handle("private-release-status", () => {
  // The private React gate has mounted; readiness is not document authorization.
  writePrivatePreflightReady({ config: privateReleaseConfig, preflight: preflightMode, userData: app.getPath("userData") });
  return privateRelease.status();
});
handle("private-release-session", () => ({ token: privateRelease.rendererCredential() }));
handle("private-release-take-auth-link", () => { const link = pendingAuthLink; pendingAuthLink = null; return link; });
handle("private-release-authorize", async (_event, token) => {
  const status = await privateRelease.authorize(token);
  if (status.authorized && privateReleaseConfig && autoUpdater) applyUpdateChannel();
  return status;
});
handle("private-release-lock", () => privateRelease.lock({ forget: true }));
handle("document-menu-state", (event, state) => {
  if (!currentCloseSender(event)) return { ok: false, error: "This frame cannot update document menus." };
  return documentMenu.update(state);
}, { onFailure: () => ({ ok: false, error: "Document menus could not be updated." }) });
registerDocumentFileIpc({
  handle,
  service: { ...documentFiles, takeInitial(owner) {
    rendererReady = true;
    if (pendingFilePath && documentsWorkspaceActive()) {
      const file = pendingFilePath; pendingFilePath = null;
      queueNativeDocumentOpen(file, { includeClassic: true });
    }
    if (pendingNativeDocumentError) { const error = pendingNativeDocumentError; pendingNativeDocumentError = null; return error; }
    const result = documentFiles.takeInitial(owner);
    // takeInitial is asynchronous; the null receipt marks the queue drained.
    return Promise.resolve(result).then((value) => { if (value.ok && !value.value) nativeDocumentQueued = false; return value; });
  } },
  ownerForEvent: (event) => {
    if (!mainWindow || mainWindow.isDestroyed() || event.sender !== mainWindow.webContents || !event.senderFrame || event.senderFrame !== mainWindow.webContents.mainFrame || !isAppUrl(event.senderFrame.url)) return null;
    return event.sender.id;
  },
});

// Export handlers answer `{ success, error }`; their callers show `error`.
function exportFailure(err) {
  return errorMessage(err);
}

// IPC: Open file dialog
handle("open-file", async (_event, args) => {
  const startDir = dialogStartDir(args?.near);
  const result = await dialog.showOpenDialog(mainWindow, {
    properties: ["openFile"],
    ...(startDir ? { defaultPath: startDir } : {}),
    filters: [
      { name: "Documents", extensions: DOCUMENT_EXTENSIONS },
      { name: "Markdown", extensions: ["md", "markdown", "mdx"] },
      { name: "CSV", extensions: ["csv", "tsv"] },
      { name: "Text", extensions: ["txt", "text", "log", "ini", "cfg", "toml"] },
      { name: "All Files", extensions: ["*"] },
    ],
  });

  if (result.canceled || result.filePaths.length === 0) {
    return null;
  }

  const filePath = result.filePaths[0];
  // Rich and structured formats use opaque byte grants, never the classic
  // UTF-8 Markdown reader. Its event opens them inside the existing shell.
  if (!OPENABLE.test(filePath) && queueNativeDocumentOpen(filePath)) return null;
  // The dialog is the user grant. Store it in main before returning the file.
  return readFilePayload(filePath, { grant: true });
}, { onFailure: () => null });

// IPC: Export PDF — the hidden-window rendering lives in export-pdf.js.
const pdfExporter = createPdfExporter({
  BrowserWindow,
  fs,
  os: require("os"),
  path,
  // The same containment rule the viewer and the HTML export use. The
  // exporter's own default knows nothing about workspace roots or attachments,
  // so a report whose logo lives one folder up printed with a hole in it.
  inlineImages: (html, docDir) => inlineExportImagesFrom(html, docDir),
  onError: (err) => logCrash("export-pdf-failed", err),
});

// `args` is `{ html, theme?, docPath?, mode? }`. The bare-string form is the
// old renderer contract and still works, so a renderer and a main process from
// different builds don't produce an export of the text "[object Object]".
//
// mode "print" is ⌘P: the same hidden window and the same rendered HTML, then
// the system print sheet instead of a file. There is no destination to choose,
// so there is no save dialog either.
handle(
  "export-pdf",
  async (_event, args) => {
    const { html, docPath, mode } =
      typeof args === "string" ? { html: args } : args || {};
    if (pdfExporter.isBusy()) {
      return {
        success: false,
        error: "Markie is already exporting a PDF. Wait for that one to finish.",
      };
    }
    if (mode === "print") {
      return pdfExporter.exportPdf({ html, docPath, mode });
    }
    const result = await dialog.showSaveDialog(mainWindow, {
      defaultPath: "document.pdf",
      filters: [{ name: "PDF", extensions: ["pdf"] }],
    });
    if (result.canceled || !result.filePath) {
      return { success: false, canceled: true };
    }
    return pdfExporter.exportPdf({ html, filePath: result.filePath, docPath });
  },
  { onFailure: (err) => ({ success: false, error: exportFailure(err) }) }
);

// IPC: write content to a known path
handle("save-file", async (_event, { filePath, content, force = false, autosave = false }) => {
  try {
    const access = fileGrants.canWrite(filePath);
    if (!access.ok) return { success: false, error: access.error };

    // Someone changed this file since Markie read it. Writing now would throw
    // their work away with no trace, so ask instead of guessing.
    //
    // `force` means the renderer already put that decision to the user — the
    // in-app conflict dialog — and they chose to overwrite. Asking again here
    // would be a second, native prompt for a question already answered.
    //
    // `autosave` means nobody asked for this write and nobody is watching it.
    // A modal would interrupt typing and a blind write would destroy the other
    // writer's work, so it refuses and hands the newer bytes back for the
    // renderer's own non-modal strip. saveConflictAction owns that decision.
    const newer = force ? null : diskMemory.changedSince(access.path);
    // Even a decided overwrite stops at the cap: the dialog that decided it
    // showed bytes that are no longer what is on disk.
    const overCap = force ? diskMemory.overCapOnDisk(access.path) : newer?.tooLarge ? newer : null;
    if (overCap) {
      // The file on disk outgrew what Markie opens, so the conflict dialog
      // could not show what it would overwrite. Nothing is written; the
      // buffer is still theirs to save under another name.
      return {
        success: false,
        error:
          `${path.basename(access.path)} on disk is now ${docTiers.formatMegabytes(overCap.size)}, ` +
          `more than Markie opens (${docTiers.formatMegabytes(docTiers.MAX_DOC_BYTES)}). ` +
          "Save your copy under another name.",
      };
    }
    const action = saveConflictAction({ autosave, force, changed: newer?.content ?? null });
    if (action === "refuse") {
      return { success: false, code: "disk-changed", path: access.path, content: newer.content, size: newer.size };
    }
    if (action === "ask") {
      const { response } = await dialog.showMessageBox(mainWindow, {
        type: "warning",
        buttons: ["Reload from disk", "Overwrite", "Cancel"],
        defaultId: 0,
        cancelId: 2,
        message: `"${path.basename(access.path)}" changed on disk since you opened it.`,
        detail:
          "Something else edited this file, most likely an agent or another editor. " +
          "Reloading discards your unsaved edits. Overwriting discards theirs.",
      });
      if (response === 2) return { success: false, canceled: true };
      if (response === 0) {
        diskMemory.remember(access.path, newer.content);
        return { success: false, code: "reloaded", path: access.path, content: newer.content, size: newer.size };
      }
      // response === 1: the user chose to overwrite, so fall through.
    }

    // What the file said a moment ago, kept where "Revert to Snapshot…" can
    // find it. A save is the only moment that copy still exists.
    snapshotBeforeWrite(access.path, content);
    writeFileAtomic(access.path, content);
    diskMemory.remember(access.path, content, { ownWrite: true });
    setCurrentDoc(access.path);
    return { success: true, path: access.path };
  } catch (err) {
    return { success: false, error: String(err) };
  }
});

// IPC: write content to a user-chosen path (Save As / Fork)
// `csvContent` is optional: a table document has a markdown form and a CSV
// form, and which one belongs on disk is decided by the extension the user
// typed in the dialog. Sending both means one write instead of a write plus a
// rewrite (which left a half-correct file behind if the second one failed).
handle("save-file-as", async (_event, { defaultName, content, csvContent }) => {
  const result = await dialog.showSaveDialog(mainWindow, {
    defaultPath: defaultName || "untitled.md",
    filters: [
      { name: "Markdown", extensions: ["md", "markdown", "mdx"] },
      { name: "CSV", extensions: ["csv"] },
      { name: "Text", extensions: ["txt", "text", "log"] },
    ],
  });
  if (result.canceled || !result.filePath) {
    return { success: false, canceled: true };
  }
  if (!OPENABLE.test(result.filePath)) {
    return { success: false, error: "Unsupported file type" };
  }
  try {
    const useCsv = /\.csv$/i.test(result.filePath) && typeof csvContent === "string";
    const bytes = useCsv ? csvContent : content;
    // Save As over a file that already exists is still an overwrite of somebody
    // else's document. capture() skips the new-file case on its own.
    snapshotBeforeWrite(result.filePath, bytes);
    writeFileAtomic(result.filePath, bytes);
    const grant = fileGrants.grantFile(result.filePath);
    const savedPath = grant.ok ? grant.path : result.filePath;
    // Record what is now on disk, so the next save of this path does not read
    // its own write as "someone else changed this file".
    diskMemory.remember(savedPath, bytes, { ownWrite: true });
    setCurrentDoc(savedPath);
    return {
      success: true,
      path: savedPath,
      name: path.basename(savedPath),
      wroteCsv: useCsv,
    };
  } catch (err) {
    return { success: false, error: String(err) };
  }
});

// IPC: rename the file on disk, same directory
handle("rename-file", async (_event, { oldPath, newName }) => {
  try {
    const access = fileGrants.canRename(oldPath, newName);
    if (!access.ok) return { success: false, error: access.error };
    fs.renameSync(access.oldPath, access.newPath);
    fileGrants.moveGrant(access.oldPath, access.newPath);
    try { registry.movePath(access.oldPath, access.newPath); } catch { /* registry best-effort */ }
    mdIndexMoved(access.oldPath, access.newPath);
    docMetaMoved(access.oldPath, access.newPath);
    return { success: true, path: access.newPath, name: access.name };
  } catch (err) {
    return { success: false, error: String(err) };
  }
});

// An HTML export that references ./diagram.png is a file that shows broken
// images the moment it is mailed anywhere. Fold the document folder's own
// images in as data: URIs first.
//
// Required lazily and defensively: this module is owned by the export track and
// may be absent in a partial checkout, and a missing picture must never be the
// reason an export fails.
function inlineExportImages(html, docPath) {
  return inlineExportImagesFrom(html, docPath ? path.dirname(String(docPath)) : null);
}

function inlineExportImagesFrom(html, docDir) {
  const text = String(html == null ? "" : html);
  if (!docDir) return text;
  try {
    const { inlineLocalImages } = require("./inline-images");
    return inlineLocalImages(text, String(docDir), {
      roots: fileGrants.assetRoots(),
      // Attachments too: a picture dragged in from the Desktop is one the user
      // chose, and an export that silently dropped it would be worse than one
      // that carries it.
      files: fileGrants.grantedFilePaths(),
    });
  } catch (err) {
    logCrash("export-html-inline-failed", err);
    return text;
  }
}

// IPC: export rendered HTML to a file
handle(
  "export-html",
  async (_event, { defaultName, html, docPath } = {}) => {
    const result = await dialog.showSaveDialog(mainWindow, {
      defaultPath: defaultName || "document.html",
      filters: [{ name: "HTML", extensions: ["html"] }],
    });
    if (result.canceled || !result.filePath) {
      return { success: false, canceled: true };
    }
    // The dialog returns whatever the user typed. An HTML export saved without
    // .html opens in nothing.
    const target = ensureExtension(result.filePath, ".html");
    writeFileAtomic(target, inlineExportImages(html, docPath));
    return { success: true, path: target };
  },
  { onFailure: (err) => ({ success: false, error: exportFailure(err) }) }
);

// IPC: export a converted copy (Word, RTF, ODT, text, Markdown). The renderer
// converts; export-document.js owns the format table, the sheet and the write.
const { createDocumentExporter } = require("./export-document");
const exportDocument = createDocumentExporter({
  dialog,
  getWindow: () => mainWindow,
  writeFile: (target, data) => writeFileAtomic(target, data),
});
handle(
  "export-document",
  async (_event, args) => exportDocument(args),
  { onFailure: (err) => ({ success: false, error: exportFailure(err) }) }
);

// ── Sync / library IPC ──
const registry = require("./registry");
const mdindex = require("./mdindex");
const sync = require("./sync");
const workspace = require("./workspace");
const examples = require("./examples");
// The servers the user trusts (Settings > Servers). Markie Cloud is always on
// it. Everything that decides whether a token or a fetch may go to an origin
// reads this list through share-origin.js: the trusted origins, the window's
// content security policy, markie://doc routing.
//
// A private build is locked to the one authentication server its release
// credential belongs to, so it never reads servers.json at all: a list left
// by a regular build on the same machine does not widen any of those. The
// file is left as it is for that build.
const serverStore = createServerStore({
  file: privateReleaseConfig ? null : path.join(app.getPath("userData"), "servers.json"),
  allowDev: isDev,
});
setTrustedOrigins(() => serverStore.origins());
const fileGrants = createFileGrants({ workspaceRoots: () => workspace.roots() });
// Module-level so a later handler can reuse the same instance rather than
// building a second one with its own hash cache.
const { createAssetSync } = require("./asset-sync");
// isExposed is what decides whether a document's references may pull files
// from anywhere this machine may draw, or only from the folder the document
// itself is in. It reads the last listing the sync engine received.
const assetSync = createAssetSync({ api: sync.api, registry, grants: fileGrants, isExposed: sync.isExposed });
sync.setAssetSync(assetSync);
// Pointers to other documents, pushed after the text the way media is.
const { createLinkSync } = require("./link-sync");
const linkSync = createLinkSync({ api: sync.api, registry });
sync.setLinkSync(linkSync);
// Repairs documents told to sync that never landed, and backfills media on
// ones that did. Runs on its own schedule below; never awaited from a caller
// that has to stay fast.
const { createReconciler } = require("./reconcile");
const reconciler = createReconciler({ sync, registry, assetSync, linkSync });
let lastReconcile = 0;
let lastReconcileResult = null;
// A run in progress, shared by every caller that arrives while it is still
// going. Without this, the force=true path (asset-reconcile) skips the
// cooldown that stops the other two callers from overlapping, and two runs
// racing over the reconciler's cursor state at once double-count.
let reconcileInFlight = null;
async function reconcileIfDue(force = false) {
  if (!sync.isConfigured() || !sync.hasPrincipal()) return lastReconcileResult;
  if (reconcileInFlight) return reconcileInFlight;
  if (!force && Date.now() - lastReconcile < 10 * 60 * 1000) return lastReconcileResult;
  lastReconcile = Date.now();
  reconcileInFlight = sync.withSessionBinding(() => reconciler.run());
  try {
    lastReconcileResult = await reconcileInFlight;
    // A pass that moved a row from "media pending" to synced changed what the
    // Library draws, and nothing else is going to say so: the pass is
    // fire-and-forget and the server's own listing did not move. Without this
    // an open Cloud panel reported "media pending" until something unrelated
    // made it look again. Only a pass that actually sent something counts:
    // mediaUnchanged is the steady state and firing on it would make this a
    // forced refetch of the whole library every ten minutes.
    if (
      (lastReconcileResult?.pushed?.length || lastReconcileResult?.mediaPushed?.length) &&
      mainWindow &&
      !mainWindow.isDestroyed()
    ) {
      mainWindow.webContents.send("library-changed");
    }
    return lastReconcileResult;
  } finally {
    reconcileInFlight = null;
  }
}
// A cloud document's pictures, kept on disk once fetched so the protocol
// handler below can answer for a folder that has no local file at all.
const { createAssetCache } = require("./asset-cache");
const assetCache = createAssetCache({
  dir: path.join(app.getPath("userData"), "asset-cache"),
  fetchAsset: sync.fetchAsset,
  // A cached picture is keyed by the reference the text wrote, and the same
  // reference can be relinked to different bytes. Ask before serving one:
  // a 304 keeps it, new bytes replace it, and no answer at all leaves it
  // showing rather than blanking a picture because the network is down.
  revalidate: async (cloudId, ref, etag) => {
    const res = await sync.fetchAsset(cloudId, ref, etag);
    if (!res) return null;
    if (res.notModified) return { fresh: true };
    if (res.gone) return { gone: true };
    return { fetched: res };
  },
});

// ── Workspace / Files-view IPC ──
const wsTry = (fn) => {
  try {
    return fn();
  } catch (err) {
    return { error: String(err) };
  }
};
handle("ws-roots", () => workspace.roots(), { onFailure: () => [] });
handle("ws-default-path", () => workspace.defaultRootPath(), { onFailure: () => "" });
// The example lands in Markie's own folder the first time that folder exists,
// whether this launch found it or the renderer just created it.
function seedWorkspaceExamples() {
  try { examples.seedExamples(workspace.defaultRootPath(), path.join(app.getPath("userData"), "seeded-examples.json")); }
  catch { /* an example is never worth a failed launch */ }
}
handle("ws-create-default", () => wsTry(() => {
  const created = workspace.createDefaultRoot();
  seedWorkspaceExamples();
  return { ok: true, path: created };
}));
handle("ws-add-root", async () => {
  const r = await dialog.showOpenDialog(mainWindow, {
    properties: ["openDirectory", "createDirectory"],
  });
  if (r.canceled || !r.filePaths[0]) return { canceled: true };
  return workspace.addRoot(r.filePaths[0]);
});
handle("ws-remove-root", (_e, p) => wsTry(() => workspace.removeRoot(p)));
handle("ws-list-dir", (_e, p) => wsTry(() => workspace.listDir(p)));
handle("ws-mkdir", (_e, { parent, name }) => wsTry(() => workspace.mkdir(parent, name)));
handle("ws-new-file", (_e, { parent, name }) => wsTry(() => workspace.newFile(parent, name)));
handle("ws-move", (_e, { src, destDir }) =>
  wsTry(() => afterWorkspaceMove(src, workspace.move(src, destDir)))
);
handle("ws-rename", (_e, { target, newName }) =>
  wsTry(() => afterWorkspaceMove(target, workspace.rename(target, newName)))
);
handle("ws-trash", async (_e, target) => {
  try {
    return await workspace.trash(target);
  } catch (err) {
    return { error: String(err) };
  }
});
handle("ws-reveal", (_e, target) => wsTry(() => workspace.reveal(target)));

// ── Terminal IPC ──
const terminal = require("./terminal");
handle("term-available", () => terminal.available(), { onFailure: () => false });
handle("term-create", (_e, context = {}) =>
  terminal.create(
    terminal.resolveContext(context, workspace.roots()),
    (id, data) => mainWindow?.webContents.send("term-data", { id, data }),
    (id) => mainWindow?.webContents.send("term-exit", { id })
  ),
  { onFailure: () => null }
);
handle("term-write", (_e, { id, data }) => terminal.write(id, data));
handle("term-resize", (_e, { id, cols, rows }) => terminal.resize(id, cols, rows));
handle("term-kill", (_e, id) => terminal.kill(id));
handle("term-external-apps", () => terminal.externalApps(), { onFailure: () => [] });
handle("term-open-external", (_e, { app, cwd }) => terminal.openExternal(app, cwd));

// ── Live Docs preview (M1, super-nightly) ──
// One Darkmown project at a time, run by the project's own `darkmown dev` and
// shown in a native view laid over the renderer's placeholder. The folder
// comes from the picker below and stays here: the renderer can start, stop
// and place the preview of that folder, and can never name a path. Every
// handler checks the build and the sender before anything else.
const liveDocs = require("./live-docs-preview");
const liveDocsRunner = liveDocs.createDevServerRunner();
let liveDocsProject = null;
let liveDocsView = null;
let liveDocsLayout = null;
let liveDocsVisible = false;

function liveDocsRefusal(event) {
  if (!nightlyEnabledInMain()) return { ok: false, phase: "error", code: "unavailable", message: "The Darkmown project preview is not in this build of Markie." };
  if (!currentCloseSender(event)) return { ok: false, phase: "error", code: "forbidden", message: "Only Markie's own window can run a preview." };
  return null;
}

function liveDocsPublicProject(project) {
  return project ? { name: project.name, root: project.root, reasons: [...project.reasons] } : null;
}

function sendLiveDocsStatus(status) {
  const payload = { ...status, project: liveDocsPublicProject(liveDocsProject) };
  if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send("live-docs-preview-status", payload);
  return payload;
}

// Where the folder picker opens: beside the last project. A dev or Markie
// Preview run can point it at a scratch project for
// scripts/live-docs-preview-check.mjs. The user still confirms the folder in
// the native picker, and stable and private builds ignore the variable.
function liveDocsPickerStart() {
  const requested = process.env.MARKIE_E2E_LIVE_DOCS_START_DIR;
  if (requested && (isDesktopPreview || !app.isPackaged) && path.isAbsolute(requested)) return requested;
  return dialogStartDir(liveDocsProject?.root) ?? undefined;
}

function openLiveDocsLink(target) {
  try { shell.openExternal(target).catch(() => logCrash("open-external-failed", "Could not open the external browser.")); }
  catch { logCrash("open-external-failed", "Could not open the external browser."); }
}

function placeLiveDocsView() {
  const view = liveDocsView;
  if (!view || !mainWindow || mainWindow.isDestroyed()) return;
  const bounds = liveDocsVisible
    ? liveDocs.previewBounds(liveDocsLayout, mainWindow.getContentBounds(), mainWindow.webContents.getZoomFactor())
    : null;
  if (!bounds) {
    // A hidden view keeps keyboard focus unless something takes it back, and
    // the keys then go to a page nobody can see.
    if (view.webContents.isFocused()) mainWindow.webContents.focus();
    view.setVisible(false);
    return;
  }
  view.setBounds(bounds);
  view.setVisible(true);
}

function removeLiveDocsView() {
  const view = liveDocsView;
  liveDocsView = null;
  if (!view) return;
  try { if (mainWindow && !mainWindow.isDestroyed()) mainWindow.contentView.removeChildView(view); } catch { /* window already gone */ }
  try { if (!view.webContents.isDestroyed()) view.webContents.close(); } catch { /* already closed */ }
}

function showLiveDocsView(origin) {
  removeLiveDocsView();
  if (!mainWindow || mainWindow.isDestroyed()) return;
  const view = new WebContentsView({ webPreferences: liveDocs.previewWebPreferences({ isPackaged: app.isPackaged }) });
  liveDocs.lockDownSession(view.webContents.session);
  liveDocs.lockNavigation(view.webContents, { origin, openExternal: openLiveDocsLink });
  view.setBackgroundColor("#ffffff");
  view.setVisible(false);
  mainWindow.contentView.addChildView(view);
  liveDocsView = view;
  placeLiveDocsView();
  view.webContents.loadURL(`${origin}/`).catch(() => { /* the page shows its own error */ });
}

async function stopLiveDocsPreview() {
  removeLiveDocsView();
  liveDocsLayout = null;
  liveDocsVisible = false;
  await liveDocsRunner.stop();
}

// Quit, crash and lock paths: nothing here may wait. A dev server that
// outlives even this is stopped by its watchdog when Markie's pipe closes.
function stopLiveDocsPreviewNow() {
  removeLiveDocsView();
  liveDocsLayout = null;
  liveDocsVisible = false;
  liveDocsRunner.stopNow();
}

handle("live-docs-preview-choose", async (event) => {
  const refused = liveDocsRefusal(event);
  if (refused) return refused;
  const defaultPath = liveDocsPickerStart();
  const result = await dialog.showOpenDialog(mainWindow, {
    title: "Open Darkmown project preview",
    message: "Choose a Darkmown project folder to preview.",
    buttonLabel: "Preview",
    properties: ["openDirectory"],
    ...(defaultPath ? { defaultPath } : {}),
  });
  if (result.canceled || !result.filePaths[0]) return { ok: false, code: "canceled", message: "" };
  const checked = liveDocs.checkProjectFolder(result.filePaths[0]);
  if (!checked.ok) return checked;
  await stopLiveDocsPreview();
  liveDocsProject = checked;
  return { ok: true, project: liveDocsPublicProject(checked) };
});

handle("live-docs-preview-start", async (event) => {
  const refused = liveDocsRefusal(event);
  if (refused) return refused;
  const project = liveDocsProject;
  if (!project) return sendLiveDocsStatus({ ok: false, phase: "error", code: "no-project", message: "Choose a Darkmown project folder first." });
  // The folder can move or change between picking it and running it.
  const checked = liveDocs.checkProjectFolder(project.root);
  if (!checked.ok) return sendLiveDocsStatus({ phase: "error", ...checked });
  if (checked.root !== project.root) return sendLiveDocsStatus({ ok: false, phase: "error", code: "moved", message: `${project.name} moved. Choose it again.` });
  removeLiveDocsView();
  sendLiveDocsStatus({ ok: true, phase: "starting" });
  const result = await liveDocsRunner.start(project.root, {
    onExit: ({ code, signal, log }) => {
      removeLiveDocsView();
      sendLiveDocsStatus({ ok: false, phase: "error", code: "exited", message: `The Darkmown dev server stopped (${signal || `exit code ${code}`}).`, log });
    },
  });
  // Stopped, or another folder picked, while this one was starting.
  if (liveDocsProject !== project || result.code === "superseded") return { ok: false, phase: "stopped", code: "superseded", message: "" };
  if (!result.ok) return sendLiveDocsStatus({ phase: "error", ...result });
  showLiveDocsView(result.origin);
  return sendLiveDocsStatus({ ok: true, phase: "ready", url: `${result.origin}/`, node: result.node });
});

handle("live-docs-preview-stop", async (event) => {
  const refused = liveDocsRefusal(event);
  if (refused) return refused;
  await stopLiveDocsPreview();
  return { ok: true };
});

handle("live-docs-preview-layout", (event, layout) => {
  const refused = liveDocsRefusal(event);
  if (refused) return refused;
  liveDocsLayout = layout && typeof layout === "object"
    ? { x: layout.x, y: layout.y, width: layout.width, height: layout.height }
    : null;
  liveDocsVisible = layout?.visible === true;
  placeLiveDocsView();
  return { ok: true };
});

// ── Live Docs projects (M3, super-nightly) ──
// The Live Docs area's list of local projects and the files of the open one
// (electron/live-docs-projects.cjs). A folder enters only through the picker
// below and stays here: the renderer names a project by an opaque id and a
// file by a project-relative path, which the service resolves under the
// project's real root. Each handler checks the build and that the sender is
// the main window's main frame before it reads its arguments. Nothing here
// starts a process.
const { createLiveDocsProjects, createLiveDocsProjectIpc } = require("./live-docs-projects.cjs");
const liveDocsProjects = createLiveDocsProjects({
  storePath: path.join(app.getPath("userData"), "live-docs-projects.json"),
  onChange: (change) => {
    if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send("live-docs-project-changed", change);
  },
});
const liveDocsProjectIpc = createLiveDocsProjectIpc({
  service: liveDocsProjects,
  enabled: nightlyEnabledInMain,
  trusted: currentCloseSender,
  pickFolder: async () => {
    const result = await dialog.showOpenDialog(mainWindow, {
      title: "Add a Live Docs project",
      message: "Choose a Darkmown project folder.",
      buttonLabel: "Add Project",
      properties: ["openDirectory"],
    });
    return result.canceled ? null : result.filePaths?.[0] ?? null;
  },
});
// Window reload, renderer crash, window close, lock and quit: the watcher
// never outlives the window it reports to.
function closeLiveDocsProjectNow() {
  liveDocsProjects.closeNow();
}
handle("live-docs-projects-list", (event, ...args) => liveDocsProjectIpc.list(event, ...args));
handle("live-docs-projects-add", (event, ...args) => liveDocsProjectIpc.add(event, ...args));
handle("live-docs-projects-remove", (event, ...args) => liveDocsProjectIpc.remove(event, ...args));
handle("live-docs-project-open", (event, ...args) => liveDocsProjectIpc.open(event, ...args));
handle("live-docs-project-close", (event, ...args) => liveDocsProjectIpc.close(event, ...args));
handle("live-docs-project-tree", (event, ...args) => liveDocsProjectIpc.tree(event, ...args));
handle("live-docs-project-read", (event, ...args) => liveDocsProjectIpc.read(event, ...args));
handle("live-docs-project-write", (event, ...args) => liveDocsProjectIpc.write(event, ...args));

handle("sync-config", async (_event, cfg) => {
  if (privateReleaseConfig && cfg?.serverURL !== PRIVATE_AUTH_ORIGIN) return { error: "Private builds use the trusted Markie authentication server." };
  if (privateReleaseConfig && !privateRelease.matchesCredential(cfg?.token)) {
    if (!cfg?.token) { privateRelease.lock({ forget: true }); return { error: "Private release authorization is required." }; }
    if (!(await privateRelease.authorize(cfg.token)).authorized) return { error: "Private release authorization is required." };
  }
  const result = sync.setConfig(cfg);
  // Whose cached pictures this machine is holding. The cache keys carry no
  // principal, so the directory has to belong to one session at a time: it
  // records the key it was bound to and empties itself when another one
  // arrives. Signing out is only one way that happens, and authentication
  // can replace account A's token with account B's directly. Asking instead
  // whether the config changed since the last push cannot work here: a new
  // main process has no last push, so a signed-in relaunch looked like a new
  // session and emptied the cache every time. If the wipe cannot finish
  // (disk trouble, a locked file), a marker asks the cache to finish the job
  // the next time it starts.
  //
  // Awaited, not fired and forgotten: the renderer's next request used to be
  // able to arrive while the wipe was still running, and a cache hit that
  // resolved before wipeTo bumped the generation handed back the outgoing
  // session's file. Same machine, same person, millisecond window.
  await assetCache.bindSession(result?.sessionKey ?? null).catch(() => assetCache.markPendingClear());
  // A push that names the signed-in user is the moment the session becomes a
  // confirmed principal, which is what reconciliation waits for.
  if (cfg.userId) void reconcileIfDue();
  return result;
});
// Every server but the primary one gets its session through here, one server
// per call, leaving the others as they are. Main checks the origin against
// the trusted list itself; the renderer naming one is not enough.
// Private builds stay on the one authentication server their release
// credential (kept with safeStorage) belongs to, so they take no other.
const PRIVATE_SERVERS_REFUSAL = "Private builds use only the Markie authentication server.";
handle("sync-session", async (_event, cfg) => {
  if (privateReleaseConfig) return { error: PRIVATE_SERVERS_REFUSAL };
  const result = sync.setSession(cfg);
  if (result?.error) return { error: result.error };
  // Same reasoning as sync-config: the cache belongs to the set of sessions.
  await assetCache.bindSession(result?.sessionKey ?? null).catch(() => assetCache.markPendingClear());
  if (cfg?.userId) void reconcileIfDue();
  return { ok: true, sessionChanged: result.sessionChanged };
});

// ── Servers (Settings > Servers) ──
// Adding is two calls on purpose. servers-probe checks the address and asks
// the server who it is; the renderer shows that name and origin; only then
// does servers-add, with the id of a check main made itself, put it on the
// list. A renderer that calls servers-add with anything else adds nothing.
const serverView = (s) => ({
  origin: s.origin,
  name: s.name,
  isDefault: !!s.isDefault,
  signIn: {
    email: s.signIn?.email !== false,
    google: s.signIn?.google === true,
    // Only when the server offers it, as servers.js keeps it.
    ...(s.signIn?.apple === true ? { apple: true } : {}),
    signup: ["open", "invite", "closed"].includes(s.signIn?.signup) ? s.signIn.signup : "open",
  },
  version: s.version ?? null,
});
// Markie Cloud says for itself whether it offers Apple (servers.js
// refreshDefault). Asked at startup and again, in the background, whenever
// the answer is stale. Only the first list waits, a moment at most, for the
// startup answer, so a sign-in screen opened straight away is not missing
// Apple and an offline start is not held up.
const firstDefaultCheck = serverStore.refreshDefault();
const DEFAULT_INFO_WAIT_MS = 1500;
handle("servers-list", async () => {
  void serverStore.refreshDefault();
  let timer;
  await Promise.race([
    firstDefaultCheck,
    new Promise((resolve) => {
      timer = setTimeout(resolve, DEFAULT_INFO_WAIT_MS);
      timer.unref?.();
    }),
  ]);
  clearTimeout(timer);
  return serverStore.list().map(serverView);
}, {
  onFailure: () => [serverView({ origin: DEFAULT_SERVER, name: "Markie Cloud", isDefault: true, signIn: { email: true, google: true, signup: "open" } })],
});
handle("servers-probe", (_event, input) => (privateReleaseConfig ? { ok: false, error: PRIVATE_SERVERS_REFUSAL } : serverStore.probe(typeof input === "string" ? input : "")), {
  onFailure: (err) => ({ ok: false, error: errorMessage(err) }),
});
handle("servers-add", (_event, probeId) => {
  if (privateReleaseConfig) return { ok: false, error: PRIVATE_SERVERS_REFUSAL };
  const res = serverStore.add(probeId);
  return res.ok ? { ok: true, server: serverView(res.server) } : res;
});
handle("servers-remove", async (_event, origin) => {
  const res = serverStore.remove(origin);
  if (!res.ok) return res;
  // Its token goes with it, and so does what it said about its documents.
  const forgotten = sync.forgetOrigin(origin);
  await assetCache.bindSession(forgotten?.sessionKey ?? null).catch(() => assetCache.markPendingClear());
  return { ok: true };
});

// The server a renderer call names, if it is one this app trusts. Anything
// else is the primary server, which is what every call meant before.
function trustedServerArg(server) {
  if (typeof server !== "string" || !server) return undefined;
  return isAllowedServerOrigin(server, { allowDev: isDev }) ? canonicalCloudOrigin(new URL(server).origin) : undefined;
}

// The renderer's REST calls to a server other than Markie Cloud: sign-in,
// sharing. The checks, the timeout and the size cap live in
// electron/server-request.js.
handle("server-request", async (_event, req) => {
  if (privateReleaseConfig) return { ok: false, status: 0, data: null, error: PRIVATE_SERVERS_REFUSAL };
  const origin = trustedServerArg(req?.origin);
  if (!origin) return { ok: false, status: 0, data: null, error: "That request isn't allowed." };
  // Main's own copy of this origin's token, from the session the renderer
  // handed the sync engine; see serverRequest for why it is not the
  // renderer's.
  return serverRequest({ ...req, origin }, { storedToken: sync.sessionToken(origin) });
}, { onFailure: () => ({ ok: false, status: 0, data: null }) });

// The renderer resolved this doc's share role against the server; the sync
// engine needs it so a save can refuse a push the server would only 403.
handle("sync-doc-role", (_event, { cloudId, role, server }) =>
  sync.setDocRole(cloudId, role, trustedServerArg(server))
);
handle("registry-track", (_event, { path: p, name, content }) => {
  try {
    const access = fileGrants.canRead(p);
    if (!access.ok) return { error: access.error };
    registry.track(access.path, name, content);
    try { app.addRecentDocument(access.path); } catch { /* not every platform keeps a list */ }
    return { ok: true };
  } catch (err) {
    return { error: String(err) };
  }
});
// Remember the role the server confirmed for a file, so a later offline
// session can honour it instead of locking the owner out of their own document.
// The account it was confirmed for is stored with it: a role is evidence about
// one user, and read back for anyone else it is worth nothing.
handle("registry-set-role", (_event, { path: p, role, userId }) => {
  try {
    if (!["owner", "editor", "viewer"].includes(role)) return { error: "bad role" };
    if (typeof userId !== "string" || !userId) return { error: "no account" };
    registry.update(p, { share_role: role, share_role_user: userId });
    return { ok: true };
  } catch (err) {
    return { error: String(err) };
  }
});

handle("registry-get", (_event, p) => {
  try {
    return registry.get(p) ?? null;
  } catch {
    return null;
  }
}, { onFailure: () => null });
// The Library indexes into `items`; a bare `{ error }` used to reach it as
// `items === undefined` and take the panel down with a TypeError.
handle("library-state", () => sync.libraryState(), {
  onFailure: (err) => ({ signedIn: false, items: [], error: errorMessage(err) }),
});
handle("doc-sync-on", (_event, { path: p, name, content, areaId, server }) =>
  sync.syncOn(p, name, content, areaId, trustedServerArg(server))
);
handle("doc-sync-off", (_event, { path: p, deleteRemote }) =>
  sync.syncOff(p, deleteRemote)
);
// Library "Delete file": Trash the local file, optionally delete the cloud
// copy, and drop the registry row. sync.trashFile refuses any path the
// registry does not already track.
handle("library-trash-file", (_event, { path: p, deleteRemote } = {}) =>
  sync.trashFile(p, deleteRemote === true, { trashItem: (target) => shell.trashItem(target) })
);
handle("doc-push", (_event, { path: p, name, content }) =>
  sync.push(p, name, content)
);
// Retry a push that failed, for a file the Library is showing but the renderer
// has not opened and so has no content for. "Unpushed" was added so the Library
// stops claiming a file is backed up when it is not; without this it is a state
// with a badge and no way out, because the update strip only appears when the
// *server* is ahead, which is exactly what an unpushed file usually is not.
// Same grant rule as open-file-path: a path the app itself advertised.
// Open the file manager with the file selected.
//
// Throttled: ⌘⌥R repeats while held, and every repeat is a Finder/Explorer
// activation. One window per half second is as fast as anyone can mean it.
const REVEAL_INTERVAL_MS = 500;
let _lastRevealAt = 0;
let _pendingReveal = null;
let _revealTimer = null;

function revealInFileManager(target) {
  const now = Date.now();
  const wait = REVEAL_INTERVAL_MS - (now - _lastRevealAt);
  if (wait > 0) {
    // Dropping the second reveal loses the one the user meant — they asked for
    // *this* file. Remember the latest request and show it when the window is
    // over instead.
    _pendingReveal = target;
    if (!_revealTimer) {
      _revealTimer = setTimeout(() => {
        _revealTimer = null;
        const next = _pendingReveal;
        _pendingReveal = null;
        if (next) revealInFileManager(next);
      }, wait);
      if (typeof _revealTimer.unref === "function") _revealTimer.unref();
    }
    return;
  }
  _lastRevealAt = now;
  shell.showItemInFolder(target);
}

// Show the open document in the OS file manager, selected and ready to drag
// somewhere else. Deliberately not ws-reveal: that one refuses anything outside
// a workspace root, and the document you are looking at is usually somewhere
// else entirely. A file Markie already has a read grant for is one the user
// opened, so pointing at it in Finder gives away nothing new.
handle("reveal-file", (_event, p) => {
  const access = isAdvertisedPath(p)
    ? fileGrants.grantFile(p)
    : fileGrants.canRead(p);
  if (!access.ok) return { error: access.error };
  if (!fs.existsSync(access.path)) {
    // Say so rather than opening a Finder window onto nothing, which reads as
    // the feature being broken.
    if (mainWindow && !mainWindow.isDestroyed()) {
      dialog.showMessageBox(mainWindow, {
        type: "warning",
        message: "That file isn't on disk anymore",
        detail: "It was moved or deleted since you opened it. Save it somewhere to get it back.",
      });
    }
    return { error: "missing" };
  }
  revealInFileManager(access.path);
  return { ok: true };
});

handle("doc-retry-push", (_event, { path: p }) => {
  const access = isAdvertisedPath(p)
    ? fileGrants.grantFile(p)
    : fileGrants.canRead(p);
  if (!access.ok) return { error: access.error };
  let content;
  try {
    content = fs.readFileSync(access.path, "utf-8");
  } catch (err) {
    return { error: `Couldn't read the file: ${err.message}` };
  }
  diskMemory.remember(access.path, content);
  return sync.push(access.path, path.basename(access.path), content);
});
// A successful cloud pull rewrote the open file on disk. Without recording
// what was written, the disk memory goes stale and the watcher (and the next
// save) reports a conflict for a change the user just accepted. Markie's own
// write, so it is recorded as one.
function refreshDiskMemory(filePath, result) {
  if (!filePath || !result || result.error) return;
  try {
    const content =
      typeof result.content === "string"
        ? result.content
        : fs.readFileSync(filePath, "utf-8");
    diskMemory.remember(filePath, content, { ownWrite: true });
  } catch {
    // The stale-hash prompt is annoying, not dangerous; never fail the pull.
  }
}

handle("doc-resolve", async (_event, { path: p, strategy }) => {
  const res = await sync.resolve(p, strategy);
  refreshDiskMemory(p, res);
  return res;
});
// The renderer owns which document is open (a new unsaved buffer has no path),
// so it can also say "watch nothing". Opens and saves re-aim the watcher in
// main via setCurrentDoc without any renderer call.
handle("watch-file", (_e, filePath) => {
  if (filePath) watchOpenFile(filePath);
  else stopWatchingOpenFile();
  return { ok: true };
});

// ── The crash journal ──
// Written ahead of the file debounce, so the window between "the user typed"
// and "the bytes are on disk" holds nothing that a kill would cost them.
handle(
  "draft-save",
  (_e, { path: docPath, name, content }) =>
    drafts().save({ path: docPath ?? null, name: name ?? null }, String(content ?? "")),
  { onFailure: (err) => ({ ok: false, error: errorMessage(err) }) }
);
handle(
  "draft-check",
  () =>
    drafts()
      .check({
        fileMtime: (p) => {
          try {
            return fs.statSync(p).mtimeMs;
          } catch {
            return null;
          }
        },
      })
      .map((entry) => ({ ...entry, content: drafts().read(entry.key) })),
  { onFailure: () => [] }
);
handle("draft-discard", (_e, key) => drafts().discard(String(key || "")), {
  onFailure: () => ({ ok: false }),
});

// ── File history ──
// One version per committed write, plus whatever an agent or another editor
// wrote while the document was open. Reading a version never touches the file.
// ── Local comments (super-nightly) ──
// The renderer may comment only on a document it was granted, the same rule
// as reading it. The store is Markie's own folder; nothing touches the file.
// Every answer is { ok, threads } or { ok: false, error }.
async function withCommentDoc(p, fn) {
  if (!localCommentsEnabled()) return { ok: false, error: "Comments on local documents are not in this build." };
  const access = fileGrants.canRead(String(p || ""));
  if (!access.ok) return { ok: false, error: access.error };
  const store = await localComments();
  // A refusal ("only your own comments") is an answer, not a crash to log.
  try { fn(store, access.path); } catch (err) { return { ok: false, error: errorMessage(err) }; }
  return { ok: true, path: access.path, threads: store.list(access.path, null) };
}
const commentFailure = { onFailure: (err) => ({ ok: false, error: errorMessage(err) }) };
handle("local-comments-list", (_e, { path: p }) => withCommentDoc(p, () => {}), commentFailure);
handle("local-comments-add", (_e, { path: p, anchor, body }) =>
  withCommentDoc(p, (store, doc) => store.addFromUser(doc, anchor, body)), commentFailure);
handle("local-comments-reply", (_e, { path: p, threadId, body }) =>
  withCommentDoc(p, (store, doc) => store.replyFromUser(doc, String(threadId || ""), body)), commentFailure);
handle("local-comments-status", (_e, { path: p, threadId, status }) =>
  withCommentDoc(p, (store, doc) => store.setStatusFromUser(doc, String(threadId || ""), status)), commentFailure);
handle("local-comments-delete", (_e, { path: p, threadId, commentId }) =>
  withCommentDoc(p, (store, doc) => store.removeOwn(doc, String(threadId || ""), String(commentId || ""))), commentFailure);

handle("history-list", (_e, p) => history().list(String(p || "")), {
  onFailure: () => [],
});
handle(
  "history-read",
  (_e, { path: p, stamp }) => ({ content: history().read(String(p || ""), String(stamp || "")) }),
  { onFailure: () => ({ content: null }) }
);
// Who wrote the text on screen, for the "Current version" row. Reads the
// file, so it goes through the same grant check as opening it.
handle(
  "history-head",
  (_e, args) => {
    const filePath = String((args && typeof args === "object" ? args.path : args) || "");
    const content = args && typeof args === "object" && typeof args.content === "string" ? args.content : undefined;
    if (!fileGrants.canRead(filePath).ok) return null;
    return history().head(filePath, content);
  },
  { onFailure: () => null }
);
// A version's name lives in history's own metadata, never in the file.
// Named versions are exempt from retention.
handle(
  "history-name",
  (_e, { path: p, stamp, name }) => {
    const filePath = String(p || "");
    if (!fileGrants.canRead(filePath).ok) return { ok: false, error: "Markie cannot read that file." };
    return stamp
      ? history().name(filePath, String(stamp), String(name ?? ""))
      : history().nameCurrent(filePath, String(name ?? ""));
  },
  { onFailure: (err) => ({ ok: false, error: errorMessage(err) }) }
);
// Which tracked files the server is ahead of. One request for the whole
// library, called on focus and on a timer, so it has to stay cheap and quiet.
handle(
  "doc-check-updates",
  async () => {
    const result = await sync.checkUpdates();
    // Piggybacks on the same timer as the update check rather than running
    // its own; not awaited, so a slow reconcile pass never holds up this
    // handler's answer.
    void reconcileIfDue();
    // A document that just landed from another machine is a new file under
    // the workspace: Browse and Projects should list it now, not after the
    // next walk of the disk.
    for (const doc of result?.landed ?? []) mdIndexAdded(doc.path);
    return result;
  },
  { onFailure: (err) => ({ updates: [], error: errorMessage(err) }) }
);
handle("asset-reconcile", () => reconcileIfDue(true));
// The server's copy, for showing what a pull would cost before doing it.
handle("doc-remote-content", (_event, { path: p }) =>
  sync.remoteContent(p)
);
handle("doc-keep-both", async (_event, { path: p, content }) => {
  const res = await sync.resolveKeepBoth(p, content);
  refreshDiskMemory(p, res);
  return res;
});
// The filter matching the suggested name goes first: macOS can hold a save to
// the first filter's extensions, which would turn Plan.wd into Plan.wd.md.
function pullSaveFilters(suggestedName) {
  const filters = [
    { name: "Markdown", extensions: ["md", "markdown", "mdx"] },
    { name: "Darkmown", extensions: ["wd"] },
    { name: "Text", extensions: ["txt", "text", "log"] },
  ];
  const ext = (/\.([^./\\]+)$/.exec(suggestedName || "")?.[1] || "").toLowerCase();
  const first = filters.findIndex((f) => f.extensions.includes(ext));
  return first > 0 ? [filters[first], ...filters.filter((_, i) => i !== first)] : filters;
}

handle("doc-pull", async (_event, { cloudId, suggestedName, server }) => {
  const result = await dialog.showSaveDialog(mainWindow, {
    defaultPath: suggestedName || "document.md",
    filters: pullSaveFilters(suggestedName),
  });
  if (result.canceled || !result.filePath) return { canceled: true };
  // The classic set plus Darkmown: a cloud-only .wd must be downloadable.
  // Same family as a landed cloud document (doc-names.js).
  if (!SAFE_DOC_EXTENSION.test(result.filePath)) return { error: "Unsupported file type" };
  const pulled = await sync.pull(cloudId, result.filePath, trustedServerArg(server));
  if (pulled?.ok) {
    fileGrants.grantFile(pulled.path);
    refreshDiskMemory(pulled.path, pulled);
  }
  return pulled;
});

// Open a shared cloud doc with one click: save it to ~/Downloads and open it,
// no "where do you want to save" dialog. Backs the "Shared with you" list.
handle("doc-open-shared", async (_event, { cloudId, suggestedName, server }) => {
  const dest = downloadsUniquePath(suggestedName || "Shared document.md");
  const res = await sync.pull(cloudId, dest, trustedServerArg(server));
  if (res && res.error) return res;
  fileGrants.grantFile(dest);
  // The file is on disk either way; say so when it could not be opened rather
  // than answering ok to a click that showed the user nothing.
  if (!openLocalFile(dest)) return { error: "Markie saved the document to Downloads but could not open it.", path: dest };
  return { ok: true, path: dest };
});

// IPC: open a file the document links to, in whatever the OS opens it with.
//
// `[the spec](spec.pdf)` did nothing at all before this: the link resolved
// against the app's own origin, the window-open handler forwards only http(s),
// and a click that is silently discarded reads as a broken app. Same access
// rule as the pictures, so a link cannot reach further than an image can, and
// shell.openPath rather than shell.openExternal because openExternal would
// honour whatever scheme the string happens to carry.
const { localOpenAction } = require("./local-open-policy");
handle("open-local-file", async (_event, { href, docDir } = {}) => {
  if (!docDir) return { ok: false, error: "Save this document first, then the link will work." };

  const target = localAssets.candidatePath(href, docDir);
  if (!target) return { ok: false, error: "That link does not point at a file." };

  // docDir resolved the relative href above; it does not authorise anything.
  // The bounds are the grants, same as the pictures.
  const allowed = localAssets.allowedRealPath(target, {
    roots: fileGrants.assetRoots(),
    files: fileGrants.grantedFilePaths(),
  });
  if (!allowed) {
    return {
      ok: false,
      error: "Markie only opens files that sit beside the document or inside your workspace.",
    };
  }

  let isDirectory = false;
  try { isDirectory = fs.statSync(allowed).isDirectory(); } catch { /* openPath reports a missing file below */ }
  const action = localOpenAction(allowed, isDirectory);
  if (action === "markie") {
    return openLocalFile(allowed) ? { ok: true } : { ok: false, error: "Markie couldn't open that file." };
  }
  if (action === "reveal") {
    // Scripts, apps and installers are shown, not run: see local-open-policy.js.
    shell.showItemInFolder(allowed);
    return { ok: true, revealed: true };
  }
  const failure = await shell.openPath(allowed);
  // openPath answers with a message on failure and an empty string on success.
  return failure ? { ok: false, error: failure } : { ok: true };
});

// IPC: what each document link in the open document is (local, cloud, none,
// unknown), so the renderer can mark the ones this account may not follow
// before anyone clicks. See electron/doc-link-open.js.
const { createDocLinkOpener } = require("./doc-link-open");
const docLinkOpener = createDocLinkOpener({ sync, registry, localAssets, land: landCloudDoc });
handle(
  "resolve-doc-links",
  async (_event, { docPath, hrefs } = {}) => {
    const list = Array.isArray(hrefs) ? hrefs.filter((h) => typeof h === "string").slice(0, 500) : [];
    return docLinkOpener.resolve(typeof docPath === "string" ? docPath : null, list);
  },
  { onFailure: () => [] }
);

// IPC: open a document link the renderer resolved as "cloud": the copy this
// machine already has, or a view-only copy landed once into Downloads.
handle(
  "open-doc-link",
  async (_event, { docPath, href } = {}) => {
    if (typeof href !== "string" || !href) return { ok: false, error: "That link does not point at a file." };
    const result = await docLinkOpener.open(typeof docPath === "string" ? docPath : null, href);
    if (!result.ok) {
      // Passed through rather than dropped: a stale "cloud" mark whose target
      // has since landed on disk answers kind "local" here, and the renderer
      // falls back to the ordinary open-local-file path instead of reporting
      // a broken link (src/lib/local-link.ts).
      return { ok: false, kind: result.kind, error: result.error ?? "That link does not point at a synced document." };
    }
    openLocalFile(result.path);
    return { ok: true };
  },
  { onFailure: (err) => ({ ok: false, error: errorMessage(err) }) }
);

// IPC: the two doors a .wd preview has out of its sandbox (super-nightly),
// both described in electron/darkmown-preview.js. Neither takes a path or an
// arbitrary URL from the renderer: one turns a lease or an already granted
// Markdown file into a picture scope for that file's folder, the other opens
// a link the user clicked, if it is a web page or a mail draft.
const darkmownLinkGate = createLinkGate();
handle("darkmown-preview-picture-scope", (event, request) => {
  if (!nightlyEnabledInMain() || !currentCloseSender(event)) return { ok: false };
  if (!request || typeof request !== "object" || Array.isArray(request) || Object.keys(request).length !== 1) return { ok: false };
  let folder = null;
  if (typeof request.leaseId === "string") {
    folder = documentFiles.leaseFolder(event.sender.id, request.leaseId);
  } else if (typeof request.markdownPath === "string" && /\.(?:md|markdown|mdx)$/i.test(request.markdownPath)) {
    // A Markdown file this window may read (Make interactive keeps its
    // pictures until the copy is saved). canRead realpaths it, and the
    // result must itself be a regular Markdown file, not a folder behind a
    // .md-named symlink.
    folder = markdownGrantFolder(fileGrants.canRead(request.markdownPath));
  }
  const host = folder ? darkmownPictureScopes.scopeFor(event.sender.id, folder) : null;
  return host ? { ok: true, base: `${ASSET_SCHEME}://${host}` } : { ok: false };
}, { onFailure: () => ({ ok: false }) });
handle("darkmown-preview-open-link", (event, href) => {
  if (!nightlyEnabledInMain() || !currentCloseSender(event)) return { ok: false };
  const target = darkmownLinkTarget(href);
  if (!target || !darkmownLinkGate.allow()) return { ok: false };
  try { shell.openExternal(target).catch(() => logCrash("open-external-failed", "Could not open the external browser.")); }
  catch { logCrash("open-external-failed", "Could not open the external browser."); return { ok: false }; }
  return { ok: true };
}, { onFailure: () => ({ ok: false }) });

// IPC: the card that appears when somebody hovers a link.
//
// Main does the fetching because the renderer's connect-src is locked to
// Markie's own API on purpose, and widening it to the whole web to draw a
// preview card would be a poor trade. Nothing is fetched when a document opens,
// only when a person points at a link: see electron/link-preview.js.
const linkPreviews = createLinkPreviews({
  // The end-to-end check serves its own page on loopback, which the guard
  // refuses by design. Nothing else ever sets this.
  allowPrivate: process.env.MARKIE_E2E === "1",
});
handle("link-preview", async (event, url) => currentCloseSender(event) ? linkPreviews.get(url) : null, {
  onFailure: () => null,
});

// IPC: open an https URL in the system browser (OAuth flows)
handle("open-external", (event, target) => {
  if (!currentCloseSender(event)) return;
  const webTarget = externalWebTarget(target);
  if (!webTarget) return;
  if (privateReleaseConfig && !privateRelease.authorized() && (new URL(webTarget).origin !== PRIVATE_AUTH_ORIGIN || !isStableDesktopAuthUrl(webTarget))) return;
  if (isDesktopPreview && isStableDesktopAuthUrl(webTarget)) {
    void dialog.showMessageBox(mainWindow, { type: "info", message: "Google and Apple sign-in are unavailable in Markie Preview.", detail: "This preview does not use installed Markie's browser callback. Use email sign-in instead." });
    return;
  }
  try { shell.openExternal(webTarget).catch(() => logCrash("open-external-failed", "Could not open the external browser.")); }
  catch { logCrash("open-external-failed", "Could not open the external browser."); }
});

// ── Browse: device-wide markdown index ──
// A scan walks the user's files, so it only ever runs because a panel asked
// for it. `_mdScanRequested` records that Browse or Skills opened this session;
// without it, focus alone used to be enough.
let _mdScanRequested = false;
let _mdLastScanAt = 0;
const MD_RESCAN_INTERVAL_MS = 5 * 60_000;

// A truncated scan stopped early (budget or depth cap), so it is a *subset* of
// what is out there. Persisting it over a fuller snapshot loses rows the user
// could see a moment ago, and the next launch seeds from the smaller list.
function keepCacheOverTruncated(result) {
  if (!result || !result.truncated) return false;
  const cached = mdindex.getCached();
  const kept = Array.isArray(cached?.files) ? cached.files.length : 0;
  if (kept <= (Array.isArray(result.files) ? result.files.length : 0)) return false;
  logCrash("mdindex-truncated", {
    reason: result.truncatedReason || null,
    scanned: result.files.length,
    cached: kept,
  });
  return true;
}

// Join the per-file metadata the Projects taxonomy needs (birthtime, the
// markie front matter declaration, the containing repo's name) onto index
// rows. Additive and best-effort: the index has to keep working even if the
// metadata table is unreadable, so a failure here returns the plain rows.
// True while the metadata pass still has files to get through.
let _mdMetaPending = false;

function mdRowsWithMeta(result) {
  if (!result || !Array.isArray(result.files)) return result;
  try {
    const { withMeta } = require("./mdmeta");
    const metaByPath = new Map(registry.metaAll().map((m) => [m.path, m]));
    // metaPending says the four extra fields are not all filled in yet. The
    // renderer needs it: a taxonomy built while repo names are still missing
    // collapses thousands of files into one enormous folder-derived project,
    // and showing that confidently for three seconds is worse than saying
    // "still organizing".
    return { ...result, metaPending: _mdMetaPending, files: withMeta(result.files, metaByPath) };
  } catch {
    return result;
  }
}

// Extracting metadata for a whole fresh index is 2+ seconds of synchronous
// file reads (measured on a 14.5k-file index), so it runs in slices with the
// event loop free in between rather than freezing the window once. Later
// passes touch only files whose mtime moved and finish in a millisecond.
const MD_META_SLICE_MS = 120;
let _mdMetaSliceTimer = null;

function mdRefreshMetaSliced(rows) {
  _mdMetaPending = true;
  if (_mdMetaSliceTimer) {
    clearTimeout(_mdMetaSliceTimer);
    _mdMetaSliceTimer = null;
  }
  let touched = 0;
  const step = () => {
    _mdMetaSliceTimer = null;
    try {
      const { refreshMeta } = require("./mdmeta");
      const { updated, remaining } = refreshMeta(rows, {
        registry,
        budgetMs: MD_META_SLICE_MS,
      });
      touched += updated;
      _mdMetaPending = remaining > 0;
      if (remaining > 0) {
        _mdMetaSliceTimer = setTimeout(step, 50);
        return;
      }
    } catch (err) {
      _mdMetaPending = false;
      logCrash("mdmeta-refresh-failed", err);
      return;
    }
    // The taxonomy the renderer already drew was built without this metadata.
    // Tell it once, at the end, rather than after every slice.
    if (touched > 0 && mainWindow && !mainWindow.isDestroyed()) {
      const cached = mdindex.getCached();
      if (cached) mainWindow.webContents.send("mdindex-updated", mdRowsWithMeta(cached));
    }
  };
  step();
}

// Run a fresh index scan, persist the snapshot, and tell the renderer.
async function mdRescanAndNotify() {
  if (!privateRelease.authorized()) return;
  _mdLastScanAt = Date.now();
  try {
    const result = await mdindex.rescan();
    _mdLastScanAt = Date.now();
    if (keepCacheOverTruncated(result)) {
      // Broadcast the fuller cache instead of the partial walk.
      const cached = mdindex.getCached();
      if (cached && mainWindow && !mainWindow.isDestroyed())
        mainWindow.webContents.send("mdindex-updated", mdRowsWithMeta(cached));
      return;
    }
    try { registry.saveIndexCache(result.files); } catch { /* cache best-effort */ }
    // Send the whole result, not just a timestamp. The renderer used to answer
    // this event by calling mdindex-refresh, which walked the disk a second
    // time for the same answer we already had in hand.
    if (mainWindow && !mainWindow.isDestroyed())
      mainWindow.webContents.send("mdindex-updated", mdRowsWithMeta(result));
    mdRefreshMetaSliced(result.files);
  } catch (err) {
    logCrash("mdindex-scan-failed", err);
  }
}

// A rename or move Markie made itself is one row changing in the index, not a
// reason to walk the disk again. Patch the cache and tell the panels that draw
// it (Browse, Projects), which otherwise showed the old name until the next
// five-minute rescan.
function mdIndexMoved(from, to) {
  try {
    let isDir = false;
    try { isDir = fs.statSync(to).isDirectory(); } catch { /* gone already */ }
    const cached = mdindex.moved(from, to, { isDir });
    if (!cached) return;
    try { registry.saveIndexCache(cached.files); } catch { /* cache best-effort */ }
    if (mainWindow && !mainWindow.isDestroyed())
      mainWindow.webContents.send("mdindex-updated", mdRowsWithMeta(cached));
  } catch (err) {
    logCrash("mdindex-move-failed", err);
  }
}

function mdIndexAdded(filePath) {
  try {
    const cached = mdindex.noteFile(filePath);
    if (!cached) return;
    try { registry.saveIndexCache(cached.files); } catch { /* cache best-effort */ }
    if (mainWindow && !mainWindow.isDestroyed())
      mainWindow.webContents.send("mdindex-updated", mdRowsWithMeta(cached));
  } catch (err) {
    logCrash("mdindex-add-failed", err);
  }
}

// The workspace module moves the registry rows itself; the index is main's.
function afterWorkspaceMove(from, result) {
  if (result && result.ok && result.path && result.path !== from) {
    mdIndexMoved(from, result.path);
    docMetaMoved(from, result.path);
  }
  return result;
}

// Return cached rows immediately (seeding from the DB snapshot on first call),
// and kick a background refresh.
handle("mdindex-scan", async () => {
  _mdScanRequested = true;
  if (!mdindex.getCached()) {
    try { mdindex.seed(registry.loadIndexCache(), null); } catch { /* no snapshot yet */ }
  }
  const cached = mdindex.getCached();
  if (Array.isArray(cached?.files) && cached.files.length) {
    try {
      // Cheap: one indexed count against the row total. If metadata is missing
      // for anything, the taxonomy is not ready to be believed yet.
      _mdMetaPending = _mdMetaPending || registry.metaAll().length < cached.files.length;
    } catch { /* meta is additive */ }
  }
  // Every Browse/Skills mount used to start a device-wide walk. Mounting a
  // panel is not new information about the disk, so honour the same interval
  // the focus-driven rescan does; the cached rows come back either way.
  if (Date.now() - _mdLastScanAt >= MD_RESCAN_INTERVAL_MS) {
    mdRescanAndNotify(); // fire-and-forget refresh
  }
  return mdRowsWithMeta(cached) || { files: [], scannedAt: null };
}, { onFailure: (err) => ({ files: [], scannedAt: null, error: errorMessage(err) }) });

// An explicit refresh (the Browse panel's own button) still walks now.
handle("mdindex-refresh", async () => {
  _mdScanRequested = true;
  _mdLastScanAt = Date.now();
  const result = await mdindex.rescan();
  _mdLastScanAt = Date.now();
  if (keepCacheOverTruncated(result)) return mdRowsWithMeta(mdindex.getCached() || result);
  try { registry.saveIndexCache(result.files); } catch { /* best-effort */ }
  mdRefreshMetaSliced(result.files);
  return mdRowsWithMeta(result);
}, { onFailure: (err) => ({ files: [], scannedAt: null, error: errorMessage(err) }) });

// ── Projects: virtual organization state ──
// Thin pass-throughs on purpose. main.js is untyped and untested, so the
// taxonomy engine lives in src/lib/projects and the decisions live in the
// registry; nothing here is allowed to have an opinion of its own.
handle(
  "projects-state",
  () => {
    const cached = registry.loadIndexCache();
    const fingerprint = registry.indexCacheFingerprint(cached);
    return {
      pins: registry.pinsAll(),
      blocks: registry.blocksAll(),
      projectNames: registry.projectsAll(),
      // Assignments written against a different index are stale by
      // definition, so a fingerprint mismatch reads as "no cache".
      assignments: registry.assignmentsGet(fingerprint),
      fingerprint,
      rulesKnownGood: registry.projectsConfigGet("rules-known-good"),
      rulesError: registry.projectsConfigGet("rules-error"),
    };
  },
  {
    onFailure: (err) => ({
      pins: [],
      blocks: [],
      projectNames: [],
      assignments: [],
      fingerprint: "",
      rulesKnownGood: null,
      rulesError: errorMessage(err),
    }),
  }
);

handle(
  "projects-save-cache",
  (_e, { fingerprint, assignments, blocks, rulesKnownGood } = {}) => {
    if (Array.isArray(blocks)) for (const b of blocks) registry.blockUpsert(b);
    if (Array.isArray(assignments)) {
      registry.assignmentsSave(String(fingerprint || ""), assignments);
    }
    if (typeof rulesKnownGood === "string") {
      registry.projectsConfigSet("rules-known-good", rulesKnownGood);
      registry.projectsConfigSet("rules-error", "");
    }
    return { ok: true };
  },
  { onFailure: (err) => ({ ok: false, error: errorMessage(err) }) }
);

handle(
  "projects-pin",
  (_e, args) => {
    if (args && args.clear) registry.pinClear(args.path);
    else registry.pinSet(args);
    return { ok: true };
  },
  { onFailure: (err) => ({ ok: false, error: errorMessage(err) }) }
);

handle(
  "projects-config",
  () => {
    const workspace = require("./workspace");
    const { ensureProjectsConfig } = require("./projects-config");
    const cfg = ensureProjectsConfig({ dir: workspace.defaultRootPath() });
    // The renderer needs the real home to resolve `~` in the user's rules, and
    // inferring it from a path is guesswork the main process does not have to
    // make anyone do.
    return { ...cfg, home: app.getPath("home") };
  },
  {
    onFailure: (err) => ({
      path: "",
      content: "",
      created: false,
      home: "",
      error: errorMessage(err),
    }),
  }
);

// Rewrites only the listing below the overview marker, from whatever is on
// disk right now, so a rule the user just typed is never clobbered. If they
// have the document open with unsaved edits, this lands as an ordinary
// external change and the existing disk-change prompt handles it.
handle(
  "projects-write-overview",
  (_e, { listing } = {}) => {
    const workspace = require("./workspace");
    const { ensureProjectsConfig, writeOverviewSection } = require("./projects-config");
    const cfg = ensureProjectsConfig({ dir: workspace.defaultRootPath() });
    const next = writeOverviewSection(cfg.content, String(listing ?? ""));
    writeFileAtomic(cfg.path, next);
    diskMemory.remember(cfg.path, next, { ownWrite: true });
    return { ok: true, path: cfg.path };
  },
  { onFailure: (err) => ({ ok: false, error: errorMessage(err) }) }
);

// Renaming a project and making one are both decisions about names only. No
// file is created, moved, or renamed on disk by either, which is the whole
// reason a virtual project is worth having.
handle(
  "projects-project-set",
  (_e, { project, customName } = {}) => {
    registry.projectSetName(project, customName ?? null);
    return { ok: true };
  },
  { onFailure: (err) => ({ ok: false, error: errorMessage(err) }) }
);

handle(
  "projects-create",
  (_e, { name } = {}) => {
    const project = String(name ?? "").trim();
    if (!project) return { ok: false, error: "A project needs a name." };
    registry.projectCreate(project);
    return { ok: true, project };
  },
  { onFailure: (err) => ({ ok: false, error: errorMessage(err) }) }
);

handle(
  "projects-block-set",
  (_e, { blockId, customName, mergeInto } = {}) => {
    if (typeof mergeInto === "string") registry.blockMerge(blockId, mergeInto);
    else registry.blockSetName(blockId, customName ?? null);
    return { ok: true };
  },
  { onFailure: (err) => ({ ok: false, error: errorMessage(err) }) }
);

// Global search: every indexed document plus every Recent file (which can sit
// outside the walked roots), matched on name, path and extracted body text.
// Results are paths the app now advertises, so opening one goes through the
// same grant rule as a Browse click.
const docText = require("./doc-text");
const SEARCH_FORMATS = new Set(docText.DOCUMENT_FORMATS);
handle("doc-search", async (_event, args) => {
  const query = typeof args?.query === "string" ? args.query.slice(0, 200) : "";
  const formats = Array.isArray(args?.formats) ? args.formats.filter((f) => SEARCH_FORMATS.has(f)) : [];
  const limit = Number.isSafeInteger(args?.limit) ? Math.min(Math.max(args.limit, 1), 200) : 60;
  const rows = new Map();
  for (const row of mdindex.getCached()?.files || []) rows.set(row.path, { ...row, format: row.format || mdindex.formatOf(row.name) });
  let recent = [];
  try { recent = registry.list(); } catch { /* registry unavailable */ }
  for (const row of recent) {
    if (!row?.path || rows.has(row.path)) continue;
    const format = mdindex.formatOf(row.name || row.path);
    if (!format) continue;
    let mtimeMs = 0;
    try { mtimeMs = fs.statSync(row.path).mtimeMs; } catch { continue; }
    rows.set(row.path, { path: row.path, name: row.name || path.basename(row.path), dir: path.dirname(row.path), mtimeMs, format });
  }
  return docText.searchDocuments([...rows.values()], query, { formats, limit });
}, { onFailure: () => ({ results: [], scanned: 0, total: 0, partial: false, error: "Search failed." }) });

handle("mdindex-stars", () => registry.listStars(), { onFailure: () => [] });
handle("mdindex-star-toggle", (_e, { path: p, kind }) =>
  registry.toggleStar(p, kind)
);

// Where the bundled Markie MCP server lives, so the Agents dialog can hand an
// agent a working `node <path>` command. Packaged: under Resources (copied via
// extraResources); dev: the repo's mcp/ next to the app path.
handle("mcp-info", () => {
  const base = app.isPackaged ? process.resourcesPath : app.getAppPath();
  return {
    serverPath: path.join(base, "mcp", "markie-mcp.mjs"),
    packaged: app.isPackaged,
  };
}, { onFailure: (err) => ({ serverPath: "", packaged: false, error: errorMessage(err) }) });

// ── Agent bridge: Markie Cloud for MCP agents ──
// agent-bridge.js is the socket, agent-cloud.js decides what an agent may do.
// The consent prompts live here because they need a window to sit on.
const AGENT_PERMISSIONS_FILE = () => path.join(app.getPath("userData"), "agent-permissions.json");
const agentPermissions = {
  get() {
    try {
      const v = JSON.parse(fs.readFileSync(AGENT_PERMISSIONS_FILE(), "utf8"));
      return v && typeof v === "object" ? v : {};
    } catch {
      return {};
    }
  },
  set(next) {
    // App settings, not a user document, so the private-build write lock does not apply.
    writeAuthorizedFileAtomic(AGENT_PERMISSIONS_FILE(), JSON.stringify({ cloudSync: next.cloudSync === "always" ? "always" : undefined }));
  },
};

async function confirmAgentCloud({ kind, name, path: filePath, email, role }) {
  if (!mainWindow || mainWindow.isDestroyed()) createWindow();
  if (mainWindow.isMinimized()) mainWindow.restore();
  mainWindow.show();
  if (process.platform === "darwin") app.focus({ steal: true });
  if (kind === "public") {
    const { response } = await dialog.showMessageBox(mainWindow, {
      type: "warning",
      buttons: ["Make Public Link", "Cancel"],
      defaultId: 1,
      cancelId: 1,
      message: `An agent wants a public link for \u201c${name}\u201d`,
      detail: `${filePath}\n\nAnyone with the link can read and download it, without a Markie account. You can revoke the link later.`,
    });
    return { allowed: response === 0 };
  }
  if (kind === "invite") {
    // Every invite, every time: it shares the document and sends real mail.
    const { response } = await dialog.showMessageBox(mainWindow, {
      type: "question",
      buttons: ["Share", "Cancel"],
      defaultId: 1,
      cancelId: 1,
      message: `An agent wants to share \u201c${name}\u201d with ${email}`,
      detail: `${filePath}\n\nThey can ${role === "editor" ? "read and edit" : "read"} it, and Markie Cloud emails them. You can remove them later in Share.`,
    });
    return { allowed: response === 0 };
  }
  const { response, checkboxChecked } = await dialog.showMessageBox(mainWindow, {
    type: "question",
    buttons: ["Put in Cloud", "Don\u2019t Allow"],
    defaultId: 0,
    cancelId: 1,
    message: `An agent wants to put \u201c${name}\u201d in Markie Cloud`,
    detail: `${filePath}\n\nIt stays private: only you can open it until you share it.`,
    checkboxLabel: "Always allow agents to put files in Markie Cloud",
    checkboxChecked: false,
  });
  return { allowed: response === 0, always: response === 0 && checkboxChecked };
}

let agentBridge = null;
function startAgentBridge() {
  if (isDesktopPreview || preflightMode || process.env.MARKIE_E2E === "1" || process.platform === "win32") return;
  const { createAgentBridge } = require("./agent-bridge");
  const { createAgentCloud } = require("./agent-cloud");
  const cloud = createAgentCloud({
    registry,
    sync,
    home: require("os").homedir(),
    unlocked: () => privateRelease.authorized(),
    confirm: confirmAgentCloud,
    permissions: agentPermissions,
    libraryChanged: () => { if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send("library-changed"); },
  });
  // An MCP write announces itself here first, so version history can name
  // the agent that made it.
  const agentHistory = require("./agent-history").createAgentHistory({
    history: history(),
    home: require("os").homedir(),
    unlocked: () => privateRelease.authorized(),
  });
  const { createAgentComments } = require("./agent-comments");
  const comments = createAgentComments({
    loadComments: localComments,
    home: require("os").homedir(),
    enabled: localCommentsEnabled,
    unlocked: () => !privateReleaseConfig || privateRelease.authorized(),
  });
  const instance = require("crypto").createHash("sha256").update(app.getPath("userData")).digest("hex").slice(0, 10);
  agentBridge = createAgentBridge({
    dir: path.join(require("os").homedir(), ".markie"),
    instance,
    info: { app: app.getName(), version: app.getVersion() },
    handlers: { ...cloud.handlers, ...agentHistory.handlers, ...comments.handlers },
  });
  agentBridge.start().catch((err) => { logCrash("agent-bridge-start-failed", err); agentBridge = null; });
}

handle("agent-permissions", () => ({ cloudSync: agentPermissions.get().cloudSync === "always" }), { onFailure: () => ({ cloudSync: false }) });
handle("agent-permissions-set", (_event, next) => {
  agentPermissions.set({ cloudSync: next && next.cloudSync === true ? "always" : undefined });
  return { cloudSync: agentPermissions.get().cloudSync === "always" };
}, { onFailure: () => ({ cloudSync: false }) });

// ── Skills: moving an installed skill to the Trash ──
// skill-trash.js decides which folders qualify; main only supplies the Trash.
let skillTrash = null;
handle(
  "skills-trash",
  (_e, folder) => {
    if (!skillTrash) {
      skillTrash = require("./skill-trash").createSkillTrash({
        trashItem: (p) => shell.trashItem(p),
      });
    }
    return skillTrash.trash(folder);
  },
  { onFailure: (err) => ({ ok: false, error: errorMessage(err) }) }
);

// ── Auto-update (electron-updater → the platform's published feed) ──
// macOS updates from a signed and notarized feed, Windows from the signed NSIS
// feed the release runbook publishes alongside the installer. Which feed an
// install reads is baked into app-update.yml at pack time from
// server/download-manifest.json, so the two never cross. Linux packages can be
// built and smoke-tested locally but must not touch either feed until their
// signing, feed files, and public URLs are approved: update-policy.js is where
// that is enforced.
let updateState = "idle"; // idle | checking | available | downloading | ready | error
let manualUpdateCheck = false;
function sendUpdate(channel, payload) {
  if (mainWindow && !mainWindow.isDestroyed()) {
    mainWindow.webContents.send(channel, payload);
  }
}

async function showUpdateMessage(options) {
  const parent = mainWindow && !mainWindow.isDestroyed() ? mainWindow : undefined;
  return dialog.showMessageBox(parent, options);
}

async function requestUpdateCheck({ manual = false } = {}) {
  if (privateReleaseConfig) {
    const status = await privateRelease.authorize(undefined, { enroll: false });
    if (!status.authorized) return { ok: false, reason: "private-release-locked" };
    applyUpdateChannel();
  }
  const policy = desktopUpdatePolicy({
    isDev,
    isPreview: isDesktopPreview,
    isPackaged: app.isPackaged,
    platform: process.platform,
  });
  if (!policy.supported) {
    if (manual) {
      await showUpdateMessage({
        type: "info",
        message: policy.message,
        detail: policy.detail,
      });
    }
    return { ok: false, reason: policy.reason };
  }

  if (updateState === "ready") {
    if (manual) {
      const { response } = await showUpdateMessage({
        type: "info",
        buttons: ["Restart & Update", "Later"],
        defaultId: 0,
        cancelId: 1,
        message: "A Markie update is ready to install.",
        detail: "Restart Markie to finish installing the downloaded update.",
      });
      if (response === 0 && (!privateReleaseConfig || (await privateRelease.authorize(undefined, { enroll: false })).authorized)) autoUpdater.quitAndInstall();
    }
    return { ok: true, state: updateState };
  }

  if (updateState === "checking" || updateState === "downloading") {
    if (manual) {
      await showUpdateMessage({
        type: "info",
        message: updateState === "checking" ? "Markie is already checking for updates." : "Markie is already downloading an update.",
      });
    }
    return { ok: true, state: updateState };
  }

  manualUpdateCheck = manual;
  updateState = "checking";
  try {
    const result = await autoUpdater.checkForUpdates();
    if (privateReleaseConfig) privateUpdateCancellation = result?.cancellationToken ?? null;
    return { ok: true };
  } catch (err) {
    updateState = "error";
    if (manualUpdateCheck) {
      manualUpdateCheck = false;
      await showUpdateMessage({
        type: "warning",
        message: "Markie couldn't check for updates.",
        detail: privateReleaseConfig ? "The private update service could not be reached." : String(err?.message ?? err ?? "Unknown updater error"),
      });
    }
    return { ok: false, reason: "error" };
  }
}

function setupAutoUpdate() {
  if (isDesktopPreview || !shouldSetupAutoUpdate({ isDev, isPackaged: app.isPackaged, platform: process.platform })) {
    return;
  }
  // Before anything else: electron-updater logs through console, and a console
  // write can throw (EPIPE on a closed stdout). An unguarded debug line during
  // quitAndInstall becomes an uncaught exception, which becomes a modal dialog,
  // which stops the app from quitting — so Squirrel waits forever and the
  // update never installs.
  autoUpdater.logger = privateReleaseConfig ? null : guardedLogger(console);
  autoUpdater.autoDownload = true;
  // A .deb reinstalls through pkexec, which asks for the admin password; that
  // prompt appearing after the window has already closed reads as something
  // gone wrong. Linux packages that need it install on "Restart & Update" only.
  const updatePolicy = desktopUpdatePolicy({ isDev, isPackaged: app.isPackaged, platform: process.platform });
  autoUpdater.autoInstallOnAppQuit = !privateReleaseConfig && updatePolicy.installOnQuit !== false;
  if (privateReleaseConfig) {
    autoUpdater.netSession.webRequest.onBeforeRequest((details, callback) => {
      const permitted = privateRelease.authorized() && details.url.startsWith(`${privateReleaseConfig.apiOrigin}/private-releases/super-nightly/`);
      callback({ cancel: !permitted });
    });
  }
  applyUpdateChannel();

  autoUpdater.on("checking-for-update", () => {
    updateState = "checking";
  });
  autoUpdater.on("update-available", (info) => {
    updateState = "available";
    sendUpdate("update-available", { version: info?.version });
    if (manualUpdateCheck) {
      manualUpdateCheck = false;
      showUpdateMessage({
        type: "info",
        message: "A Markie update is available.",
        detail: `Version ${info?.version ?? "latest"} is downloading in the background. Markie will prompt you when it is ready to install.`,
      });
    }
  });
  autoUpdater.on("update-not-available", () => {
    updateState = "idle";
    if (manualUpdateCheck) {
      manualUpdateCheck = false;
      showUpdateMessage({
        type: "info",
        message: "Markie is up to date.",
        detail: `You are running Markie ${app.getVersion()}.`,
      });
    }
  });
  autoUpdater.on("download-progress", (p) => {
    updateState = "downloading";
    sendUpdate("update-progress", { percent: Math.round(p?.percent ?? 0) });
  });
  autoUpdater.on("update-downloaded", (info) => {
    updateState = "ready";
    sendUpdate("update-ready", { version: info?.version });
  });
  autoUpdater.on("error", (err) => {
    updateState = "error";
    // Don't surface noisy network errors to the user; just log.
    console.error("auto-update error:", privateReleaseConfig ? "Private update request failed." : err == null ? "unknown" : String(err));
    if (manualUpdateCheck) {
      manualUpdateCheck = false;
      showUpdateMessage({
        type: "warning",
        message: "Markie couldn't check for updates.",
        detail: privateReleaseConfig ? "The private update service could not be reached." : String(err?.message ?? err ?? "Unknown updater error"),
      });
    }
  });

  // Check shortly after launch, then every 6 hours while running.
  const check = () => requestUpdateCheck().catch(() => {});
  setTimeout(check, 10_000);
  setInterval(check, 6 * 60 * 60 * 1000);
}

// Point the updater at the channel this install follows. Called at setup and
// again whenever the user flips the Settings toggle, so the change takes effect
// without a relaunch.
function applyUpdateChannel() {
  if (isDesktopPreview) return { optedIn: false, channel: null, allowDowngrade: false };
  if (privateReleaseConfig) {
    if (!privateRelease.authorized()) return { optedIn: false, channel: "super-nightly", allowDowngrade: false };
    const settings = privateRelease.updaterSettings();
    autoUpdater.setFeedURL(settings); autoUpdater.requestHeaders = settings.requestHeaders;
    autoUpdater.disableDifferentialDownload = true;
    autoUpdater.channel = "super-nightly"; autoUpdater.allowPrerelease = true; autoUpdater.allowDowngrade = false;
    return { optedIn: false, channel: "super-nightly", allowDowngrade: false };
  }
  const userData = app.getPath("userData");
  const currentVersion = app.getVersion();
  settleLeftEarly(userData, currentVersion);
  const { optedIn, leftEarlyFrom } = readChannelPrefs(userData);
  const { channel, allowDowngrade } = updaterSettingsFor({
    optedIn,
    currentVersion,
    leftEarlyFrom,
  });
  // A build made by electron-builder.update-harness.cjs, and only such a build,
  // may be pointed at a loopback feed for the Mac cutover handoff check. Every
  // real build answers null here; see update-harness.js.
  const harnessFeed = updateHarnessFeed({ isPackaged: app.isPackaged, metadata: require("../package.json"), env: process.env });
  if (harnessFeed) autoUpdater.setFeedURL(harnessFeed);
  // The channel setter turns allowDowngrade on inside electron-updater, so the
  // explicit value has to be assigned after it.
  autoUpdater.channel = channel;
  // Leaving early access means walking back down to stable; see update-channel.js.
  autoUpdater.allowDowngrade = allowDowngrade;
  return { optedIn, channel, allowDowngrade };
}

// IPC: renderer asks for the latest known update status / triggers a check
handle("update-status", () => updateState, { onFailure: () => "idle" });
// IPC: the beta-channel opt-in. Reachable only from inside the app, which is
// what keeps the channel unlisted — nothing on the website can enrol anyone.
handle(
  "update-channel-get",
  () => ({
    optedIn: !privateReleaseConfig && !isDesktopPreview && readBetaOptIn(app.getPath("userData")),
    currentVersion: app.getVersion(),
  }),
  // Stable is the safe answer to "I can't tell", matching readBetaOptIn.
  { onFailure: () => ({ optedIn: false, currentVersion: "" }) }
);
handle(
  "update-channel-set",
  async (_e, optedIn) => {
    if (privateReleaseConfig) return { ok: false, error: "Private builds cannot switch to stable or beta updates." };
    if (isDesktopPreview) return { ok: false, error: "Preview builds do not use the stable or beta update channels." };
    const saved = writeBetaOptIn(app.getPath("userData"), optedIn === true, {
      currentVersion: app.getVersion(),
    });
    if (!saved) return { ok: false, error: "Couldn't save that preference." };
    const applied = applyUpdateChannel();
    // Check straight away: opting in should find the beta now, and opting out
    // should start the walk back to stable rather than waiting up to six hours.
    requestUpdateCheck().catch(() => {});
    return { ok: true, ...applied };
  },
  { onFailure: (err) => ({ ok: false, error: errorMessage(err) }) }
);
handle("check-for-updates", () => requestUpdateCheck({ manual: true }), {
  onFailure: (err) => ({ ok: false, reason: "error", error: errorMessage(err) }),
});
// IPC: user accepted the update — quit and install the downloaded version.
//
// Answers the renderer instead of returning nothing, because a failure here is
// invisible from the other side: the button says "Restarting…" and waits for a
// quit that is never coming. On success this call does not return at all.
handle("quit-and-install", async () => {
  if (isDesktopPreview) return { ok: false, reason: "preview" };
  if (privateReleaseConfig && !(await privateRelease.authorize(undefined, { enroll: false })).authorized) return { ok: false, reason: "private-release-locked" };
  if (updateState !== "ready") return { ok: false, reason: "not-ready" };
  try {
    autoUpdater.quitAndInstall();
    return { ok: true };
  } catch (err) {
    updateState = "error";
    return {
      ok: false,
      reason: "error",
      error: privateReleaseConfig ? "The private update could not be installed." : String(err?.message ?? err ?? "Unknown updater error"),
    };
  }
}, { onFailure: () => null });

// IPC: make Markie the default app for Markdown files (macOS).
// LaunchServices has no first-party CLI, so we drive it through a tiny Swift
// snippet that calls LSSetDefaultRoleHandlerForContentType for the Markdown
// UTI. Requires the Xcode command line tools (`swift`) and the *packaged*
// app — in dev the running bundle is Electron, not Markie.
const MARKIE_BUNDLE_ID = "com.zvn.markie";
const MARKDOWN_UTI = "net.daringfireball.markdown"; // covers .md + .markdown

// `swift <file>` compiles before it runs. On a cold toolchain that is seconds,
// and if the toolchain is half-installed it can be forever — with the renderer
// waiting on an invoke() that never answers.
const SWIFT_TIMEOUT_MS = 5_000;

// Run a one-off Swift snippet, resolving { code, stdout } (or an error string).
function runSwift(src) {
  const { spawn } = require("child_process");
  const os = require("os");
  const tmp = path.join(os.tmpdir(), `markie-${Date.now()}-${Math.round(performance.now())}.swift`);
  return new Promise((resolve) => {
    try {
      fs.writeFileSync(tmp, src, "utf-8");
    } catch (err) {
      return resolve({ error: String(err) });
    }
    let child;
    try {
      child = spawn("swift", [tmp], { stdio: ["ignore", "pipe", "ignore"] });
    } catch {
      fs.rmSync(tmp, { force: true });
      return resolve({ error: "swift-missing" });
    }
    let out = "";
    let settled = false;
    const finish = (value) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      try { fs.rmSync(tmp, { force: true }); } catch { /* temp file, best effort */ }
      resolve(value);
    };
    const timer = setTimeout(() => {
      try { child.kill("SIGKILL"); } catch { /* already gone */ }
      finish({ error: "timeout" });
    }, SWIFT_TIMEOUT_MS);
    child.stdout.on("data", (d) => (out += d.toString()));
    child.on("error", (err) => {
      finish({ error: err.code === "ENOENT" ? "swift-missing" : String(err) });
    });
    child.on("exit", (code) => {
      finish({ code, stdout: out.trim() });
    });
  });
}

// IPC: is Markie already the default handler for Markdown? Lets the UI hide
// the "set default" prompt when it's already set, instead of nagging.
// Cached: the Library asks on every mount, and the answer only changes when
// this app changes it (set-default-md clears the cache) or the user changes it
// in System Settings, which is not worth a Swift compile per panel open.
let _defaultMdStatus = null;

handle("default-md-status", async () => {
  if (isDesktopPreview) return { supported: false, isDefault: false };
  if (!supportsMarkdownDefaultHandler({ platform: process.platform, isPackaged: app.isPackaged })) {
    return { supported: false, isDefault: false };
  }
  if (_defaultMdStatus) return _defaultMdStatus;
  const res = await runSwift(
    [
      "import Foundation",
      "import CoreServices",
      `let h = LSCopyDefaultRoleHandlerForContentType("${MARKDOWN_UTI}" as CFString, .all)?.takeRetainedValue() as String?`,
      'print(h ?? "")',
    ].join("\n")
  );
  // Cache the failure too. A missing Swift toolchain or a LaunchServices
  // timeout answers the same way every time this session, and re-running the
  // compile per panel mount only makes the panel slower.
  if (res.error) {
    _defaultMdStatus = { supported: false, isDefault: false };
    return _defaultMdStatus;
  }
  _defaultMdStatus = {
    supported: true,
    isDefault: res.stdout.toLowerCase() === MARKIE_BUNDLE_ID,
  };
  return _defaultMdStatus;
}, { onFailure: () => ({ supported: false, isDefault: false }) });

handle("set-default-md", async () => {
  if (isDesktopPreview) return { ok: false, error: "Markie Preview does not change installed file associations." };
  const unsupported = markdownDefaultHandlerUnavailable({
    platform: process.platform,
    isPackaged: app.isPackaged,
  });
  if (unsupported) return unsupported;
  _defaultMdStatus = null; // whatever it was, this call is about to change it
  _defaultAppsStatus = null;
  const res = await runSwift(
    [
      "import Foundation",
      "import CoreServices",
      `let b = "${MARKIE_BUNDLE_ID}" as CFString`,
      `let s = LSSetDefaultRoleHandlerForContentType("${MARKDOWN_UTI}" as CFString, .all, b)`,
      "exit(s == 0 ? 0 : 1)",
    ].join("\n")
  );
  if (res.error === "swift-missing") {
    return { ok: false, error: "Swift isn't installed. Run: xcode-select --install" };
  }
  if (res.error === "timeout") {
    return { ok: false, error: "LaunchServices didn't answer in time. Try again." };
  }
  if (res.error) return { ok: false, error: res.error };
  return res.code === 0
    ? { ok: true }
    : { ok: false, error: "LaunchServices rejected the change." };
});

// IPC: default app per file type, for every format Markie fully edits.
// One Swift compile answers for all of them; the answer is cached the same way
// as the Markdown-only status above and cleared by any change made here.
const defaultApps = require("./default-apps");
let _defaultAppsStatus = null;

function defaultAppsPayload(formats, supported, error) {
  return {
    supported,
    formats,
    pending: defaultApps.PENDING_DEFAULT_FORMATS.map(({ id, label, extensions, reason }) => ({ id, label, extensions, reason })),
    ...(error ? { error } : {}),
  };
}

function unsupportedDefaultApps(error) {
  return defaultAppsPayload(defaultApps.DEFAULT_APP_FORMATS.map(({ id, label, extensions }) => ({ id, label, extensions, isDefault: false })), false, error);
}

// Vault secrets leave through here so the 30-second clear works after Markie
// loses focus, and so locking the vault or quitting clears them at once.
const secretClipboard = require("./secret-clipboard").createSecretClipboard(clipboard);
handle("secret-clipboard-copy", (event, text) => {
  if (!mainWindow || event.sender !== mainWindow.webContents) return { ok: false, error: "Not available here." };
  return secretClipboard.copy(text);
}, { onFailure: () => ({ ok: false, error: "Couldn't copy." }) });
handle("secret-clipboard-clear", () => ({ ok: true, cleared: secretClipboard.clearNow() }), { onFailure: () => ({ ok: false }) });

// Touch ID unlock for the vault. The device secret is released only to the
// main window's own app frame, and only after promptTouchID succeeds.
const vaultTouchId = require("./vault-touch-id").createVaultTouchId({ safeStorage, systemPreferences, userData: app.getPath("userData") });
// Same sender rule as secret-clipboard-copy, plus the main frame and app URL.
const fromVaultWindow = (event) => currentCloseSender(event);
handle("vault-touch-id-available", (event, vaultId) => {
  if (!fromVaultWindow(event)) return { available: false, enrolled: false };
  return vaultTouchId.status(vaultId);
}, { onFailure: () => ({ available: false, enrolled: false }) });
handle("vault-touch-id-enroll", (event, vaultId, secret) => {
  if (!fromVaultWindow(event)) return { ok: false, reason: "unavailable" };
  return vaultTouchId.enroll(vaultId, secret);
}, { onFailure: () => ({ ok: false, reason: "unavailable" }) });
handle("vault-touch-id-unlock", (event, vaultId) => {
  if (!fromVaultWindow(event)) return { ok: false, reason: "unavailable" };
  return vaultTouchId.unlock(vaultId);
}, { onFailure: () => ({ ok: false, reason: "unavailable" }) });
handle("vault-touch-id-confirm", (event, vaultId, action, label) => {
  if (!fromVaultWindow(event)) return { ok: false, reason: "unavailable" };
  return vaultTouchId.confirm(vaultId, action, label);
}, { onFailure: () => ({ ok: false, reason: "unavailable" }) });
handle("vault-touch-id-remove", (event, vaultId) => {
  if (!fromVaultWindow(event)) return { ok: false };
  return vaultTouchId.remove(vaultId);
}, { onFailure: () => ({ ok: false }) });

handle("default-apps-status", async () => {
  if (isDesktopPreview) return unsupportedDefaultApps("Markie Preview does not change installed file associations.");
  const unavailable = markdownDefaultHandlerUnavailable({ platform: process.platform, isPackaged: app.isPackaged });
  if (unavailable) return unsupportedDefaultApps(unavailable.error);
  if (_defaultAppsStatus) return _defaultAppsStatus;
  const utis = defaultApps.DEFAULT_APP_FORMATS.flatMap((format) => format.utis);
  const res = await runSwift(defaultApps.statusScript(utis));
  if (res.error) {
    _defaultAppsStatus = unsupportedDefaultApps(res.error === "swift-missing" ? "Swift isn't installed. Run: xcode-select --install" : "LaunchServices didn't answer.");
    return _defaultAppsStatus;
  }
  _defaultAppsStatus = defaultAppsPayload(defaultApps.parseStatus(res.stdout), true);
  return _defaultAppsStatus;
}, { onFailure: () => unsupportedDefaultApps("Couldn't read the default apps.") });

handle("default-apps-set", async (_event, args) => {
  if (isDesktopPreview) return { ok: false, error: "Markie Preview does not change installed file associations." };
  const unavailable = markdownDefaultHandlerUnavailable({ platform: process.platform, isPackaged: app.isPackaged });
  if (unavailable) return unavailable;
  const ids = Array.isArray(args?.ids) ? args.ids : [];
  const formats = ids.map((id) => defaultApps.formatById(id)).filter(Boolean);
  if (!formats.length) return { ok: false, error: "Choose a file type Markie can open by default." };
  _defaultAppsStatus = null;
  _defaultMdStatus = null;
  const res = await runSwift(defaultApps.setScript(formats.flatMap((format) => format.utis)));
  if (res.error === "swift-missing") return { ok: false, error: "Swift isn't installed. Run: xcode-select --install" };
  if (res.error === "timeout") return { ok: false, error: "LaunchServices didn't answer in time. Try again." };
  if (res.error) return { ok: false, error: res.error };
  return res.code === 0 ? { ok: true } : { ok: false, error: "LaunchServices rejected part of the change." };
}, { onFailure: () => ({ ok: false, error: "Couldn't change the default apps." }) });

// IPC: renderer signals it has mounted and asks for any queued file
handle("get-initial-file", () => {
  rendererReady = true;
  setTimeout(() => { if (nativeDocumentQueued && mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send("document-file-opened"); }, 0);
  // The packaging gate watches for this. It is written from the handshake the
  // renderer only makes once React has mounted, which is the thing the gate is
  // actually trying to establish — a window whose HTML parsed but whose app
  // crashed on mount looks identical from the outside.
  if (preflightMode) {
    try {
      fs.writeFileSync(path.join(app.getPath("userData"), "preflight-ready"), "1");
    } catch {
      // The gate times out and says so; nothing here is worth crashing for.
    }
  }
  // Flush a deep link that landed during cold start (OAuth browser hand-off).
  if (pendingDeepLink) {
    const link = pendingDeepLink;
    pendingDeepLink = null;
    // defer a tick so the renderer's listeners are wired before we send
    setTimeout(() => {
      if (mainWindow && !mainWindow.isDestroyed()) {
        mainWindow.webContents.send("deep-link", link);
      }
    }, 0);
  }
  if (!pendingFilePath) return null;
  const payload = readFilePayload(pendingFilePath, { grant: true });
  pendingFilePath = null;
  return payload;
}, { onFailure: () => null });

// IPC: Open file from a path already granted by a dialog, OS event, drop, or workspace root.
// A path the app itself advertised to the renderer — a Library/Recent registry
// entry or a Browse/Skills index hit — is the user's own listed markdown, so
// clicking it must open. Grant those; everything else still needs a prior
// grant (open dialog, drag-drop, deep link) or a workspace root.
// The index can hold tens of thousands of rows and this runs on every open, so
// the membership test is a Set built once per scan rather than a linear scan
// per click. Keyed on the cached result object: a new scan replaces it.
let _advertisedSource = null;
let _advertisedPaths = null;

function advertisedPathSet() {
  const cached = mdindex.getCached();
  if (!cached) return null;
  if (_advertisedSource !== cached) {
    _advertisedSource = cached;
    _advertisedPaths = new Set((cached.files || []).map((f) => f.path));
  }
  return _advertisedPaths;
}

function isAdvertisedPath(p) {
  try {
    if (registry.get(p)) return true;
  } catch {
    // registry unavailable — fall through to the index
  }
  return !!advertisedPathSet()?.has(p);
}

handle("open-file-path", async (event, filePath) => {
  // Explicit rich-file drops use the existing opaque queue, never the classic
  // UTF-8 reader. A caller without that exact owner/path drop grant gets null.
  if (!OPENABLE.test(filePath)) {
    if (!currentCloseSender(event)) return null;
    // A drop grant wins when there is one. Otherwise a path Markie itself
    // listed (a Browse/search row or a Recent entry) opens the way a Finder
    // double-click does: clicking a DOCX in Browse used to do nothing at all.
    if (!queueNativeDocumentOpen(filePath, { dropOwner: event.sender.id }) && typeof filePath === "string" && isAdvertisedPath(filePath)) {
      queueNativeDocumentOpen(filePath);
    }
    return null;
  }
  return readFilePayload(filePath, { grant: isAdvertisedPath(filePath) });
}, { onFailure: () => null });

// Synchronous so preload can grant a dropped/selected File before renderer code
// calls open-file-path with the returned path.
// The renderer's error boundary reports here. `send`, not `invoke`: the
// renderer is mid-crash and has nothing useful to do with an answer. Only the
// three strings are kept, and each is capped — a stack from a loop can be
// megabytes, and this is a log file the user is meant to be able to read.
const RENDERER_DETAIL_LIMIT = 8 * 1024;
function sanitizeRendererDetail(detail) {
  const out = {};
  if (!detail || typeof detail !== "object") return out;
  let budget = RENDERER_DETAIL_LIMIT;
  for (const key of ["source", "scope", "message", "stack", "componentStack"]) {
    const value = detail[key];
    if (typeof value !== "string" || value === "" || budget <= 0) continue;
    out[key] = value.length > budget ? value.slice(0, budget) : value;
    budget -= out[key].length;
  }
  return out;
}

ipcMain.on("log-renderer-error", (_event, detail) => {
  logCrash("renderer", sanitizeRendererDetail(detail));
});

// The "Send crash and error reports" switch. On unless the user turned it
// off; an unreadable choice reads as off (electron/crash-reporting.js).
handle(
  "crash-consent-get",
  () => ({ enabled: readCrashConsent(app.getPath("userData")) }),
  { onFailure: () => ({ enabled: false }) }
);
handle(
  "crash-consent-set",
  (_e, enabled) => {
    const send = enabled === true;
    const saved = writeCrashConsent(app.getPath("userData"), send);
    // Off takes effect at once: what was waiting to be sent is deleted too.
    if (saved && !send) crashReporterInstance().discard();
    return saved
      ? { ok: true, enabled: send }
      : { ok: false, error: "Couldn't save that preference." };
  },
  // The settings UI truth-tests res.ok; the default { error } shape would
  // read as a silent success.
  { onFailure: () => ({ ok: false, error: "Couldn't save that preference." }) }
);
// revealCrashLog is a hoisted declaration below; it already shows the
// "no crashes recorded yet" dialog when the log is empty.
handle("crash-log-reveal", () => {
  revealCrashLog();
  return { ok: true };
}, { onFailure: () => ({ ok: false }) });

ipcMain.on("grant-file-path", (event, filePath) => {
  if (!privateRelease.authorized() || privateReleaseConfig && !currentCloseSender(event)) { event.returnValue = false; return; }
  if (!OPENABLE.test(filePath)) {
    const result = currentCloseSender(event) ? documentFiles.grantDroppedFile(event.sender.id, filePath) : null;
    event.returnValue = !!(result?.ok && result.value);
    return;
  }
  const grant = fileGrants.grantFile(filePath);
  event.returnValue = grant.ok;
});

// A file dragged onto a document, which is a different thing from a file
// dragged into the app to open. Any type is allowed, because an attachment is
// a picture, a clip, a PDF or a zip, and the grant it earns is only "this one
// file may be shown or opened", never "this file may be loaded or written".
// Synchronous to match grant-file-path: the drop handler needs an answer before
// it decides whether it handled the drop, and the work is a stat.
ipcMain.on("attach-file-path", (event, filePath) => {
  if (!privateRelease.authorized() || privateReleaseConfig && !currentCloseSender(event)) { event.returnValue = null; return; }
  const grant = fileGrants.grantAttachment(filePath);
  event.returnValue = grant.ok ? grant.path : null;
});

// App menu
//
// The app-name menu is a macOS convention, and `hide`/`hideOthers`/`unhide` are
// macOS roles: on Windows the same template renders a stray "Markie" menu full
// of items that do nothing. Elsewhere its useful entries move into File.
const isMac = process.platform === "darwin";

// Show the crash log so a bug report can carry it. Not an IPC channel: the
// renderer is exactly the thing that may have just died.
function revealCrashLog() {
  if (!privateRelease.authorized()) return;
  try {
    const target = crashLog().path;
    // Creating the file to reveal it hands the user an empty log and makes
    // "nothing has gone wrong" look like "we lost the record".
    if (!target || !fs.existsSync(target)) {
      dialog.showMessageBox(
        mainWindow && !mainWindow.isDestroyed() ? mainWindow : undefined,
        {
          type: "info",
          message: "No crashes have been recorded yet.",
          detail: "If Markie does crash, this is where the report will be.",
        }
      );
      return;
    }
    shell.showItemInFolder(target);
  } catch (err) {
    logCrash("reveal-crash-log-failed", err);
  }
}

// Finder on macOS, File Explorer on Windows, and neither name is right on Linux.
const crashLogMenuLabel =
  process.platform === "darwin"
    ? "Reveal Crash Log in Finder"
    : process.platform === "win32"
      ? "Show Crash Log in Explorer"
      : "Show Crash Log";

const settingsItem = {
  label: "Settings…",
  accelerator: "CmdOrCtrl+,",
  click: () => mainWindow?.webContents.send("menu-settings"),
};

// Straight to Settings > Files, where Markie sets the Finder default for each
// format it fully edits. macOS has no system pane to link to instead.
const defaultAppsItem = {
  label: "Default Apps for File Types…",
  click: () => mainWindow?.webContents.send("menu-settings", "files"),
};

const updatesItem = {
  label: "Check for Updates…",
  click: () => requestUpdateCheck({ manual: true }),
};

const template = [
  ...(isMac
    ? [
        {
          label: app.name,
          submenu: [
            { role: "about" },
            { type: "separator" },
            settingsItem,
            defaultAppsItem,
            updatesItem,
            { type: "separator" },
            { role: "hide" },
            { role: "hideOthers" },
            { role: "unhide" },
            { type: "separator" },
            { role: "quit" },
          ],
        },
      ]
    : []),
  {
    label: "File",
    submenu: [
      {
        label: "New File",
        accelerator: "CmdOrCtrl+N",
        click: () => mainWindow?.webContents.send("menu-new-file"),
      },
      {
        label: "Open…",
        accelerator: "CmdOrCtrl+O",
        click: () => mainWindow?.webContents.send("menu-open-file"),
      },
      { type: "separator" },
      {
        label: "Library…",
        accelerator: "CmdOrCtrl+L",
        click: () => mainWindow?.webContents.send("menu-library"),
      },
      {
        label: "Search All Documents…",
        accelerator: "CmdOrCtrl+Shift+F",
        click: () => mainWindow?.webContents.send("menu-global-search"),
      },
      { type: "separator" },
      {
        label: "Save",
        accelerator: "CmdOrCtrl+S",
        click: () => mainWindow?.webContents.send("menu-save"),
      },
      {
        label: "Save As…",
        accelerator: "CmdOrCtrl+Shift+S",
        click: () => mainWindow?.webContents.send("menu-save-as"),
      },
      {
        id: REVERT_MENU_ID,
        label: "History…",
        // Enabled by refreshRevertMenuItem() once the open document has
        // versions; an item that opens an empty list is worse than a grey one.
        enabled: false,
        click: () => mainWindow?.webContents.send("menu-history"),
      },
      {
        id: "markdown-fork",
        label: "Duplicate (Fork)",
        accelerator: "CmdOrCtrl+Shift+D",
        click: () => mainWindow?.webContents.send("menu-fork"),
      },
      {
        id: "markdown-reveal",
        label:
          process.platform === "darwin"
            ? "Reveal in Finder"
            : process.platform === "win32"
              ? "Show in Explorer"
              : "Show in File Manager",
        accelerator: "CmdOrCtrl+Alt+R",
        click: () => mainWindow?.webContents.send("menu-reveal"),
      },
      { type: "separator" },
      {
        id: "markdown-print",
        label: "Print…",
        accelerator: "CmdOrCtrl+P",
        click: () => mainWindow?.webContents.send("menu-print"),
      },
      {
        label: "Export",
        submenu: [
          {
            id: "markdown-export-pdf-dark",
            label: "PDF (Dark)…",
            click: () => mainWindow?.webContents.send("menu-export-pdf", "dark"),
          },
          {
            id: "markdown-export-pdf-light",
            label: "PDF (Light)…",
            click: () => mainWindow?.webContents.send("menu-export-pdf", "light"),
          },
          {
            id: "markdown-export-html",
            label: "HTML…",
            click: () => mainWindow?.webContents.send("menu-export-html"),
          },
        ],
      },
      { type: "separator" },
      ...(isMac
        ? [{ role: "close" }]
        : [settingsItem, updatesItem, { type: "separator" }, { role: "quit" }]),
    ],
  },
  {
    label: "Edit",
    submenu: [
      // Not { role: "undo" }. The native role runs the webContents' own undo,
      // which knows about form fields and nothing else: in a ProseMirror or
      // CodeMirror document it either does nothing or undoes something the
      // editor's history has no record of. ⌘Z has to reach whichever editor has
      // focus, so the renderer decides.
      {
        label: "Undo",
        accelerator: "CmdOrCtrl+Z",
        click: () => mainWindow?.webContents.send("menu-undo"),
      },
      {
        label: "Redo",
        // Shift+Cmd+Z on macOS, and Ctrl+Y is the Windows habit. Both are
        // registered; Electron takes the first and the renderer handles the
        // other through its own key handler.
        accelerator: process.platform === "darwin" ? "Shift+CmdOrCtrl+Z" : "CmdOrCtrl+Y",
        click: () => mainWindow?.webContents.send("menu-redo"),
      },
      { type: "separator" },
      { role: "cut" },
      { role: "copy" },
      { role: "paste" },
      { role: "selectAll" },
      { type: "separator" },
      // Find lives in the Edit menu because that is where people look for it,
      // and the accelerators have to be declared here: a menu accelerator
      // consumes the key before the page sees it, so leaving Find out of the
      // menu is not neutral, it is the only reason ⌘F ever reached the
      // renderer.
      {
        label: "Find…",
        accelerator: "CmdOrCtrl+F",
        click: () => mainWindow?.webContents.send("menu-find"),
      },
      {
        label: "Find and Replace…",
        accelerator: "CmdOrCtrl+Alt+F",
        click: () => mainWindow?.webContents.send("menu-find-replace"),
      },
      { type: "separator" },
      {
        id: "markdown-format-tables",
        label: "Format Tables",
        accelerator: "CmdOrCtrl+Alt+T",
        click: () => mainWindow?.webContents.send("menu-format-tables"),
      },
    ],
  },
  {
    label: "View",
    submenu: [
      {
        id: "markdown-view-rich",
        label: "Rich Text",
        accelerator: "CmdOrCtrl+1",
        click: () => mainWindow?.webContents.send("set-mode", "preview"),
      },
      {
        id: "markdown-view-source",
        label: "Markdown Source",
        accelerator: "CmdOrCtrl+2",
        click: () => mainWindow?.webContents.send("set-mode", "edit"),
      },
      {
        id: "markdown-view-split",
        label: "Split",
        accelerator: "CmdOrCtrl+3",
        click: () => mainWindow?.webContents.send("set-mode", "split"),
      },
      { type: "separator" },
      {
        id: "markdown-zoom-in",
        label: "Zoom In",
        accelerator: "CmdOrCtrl+=",
        click: () => mainWindow?.webContents.send("menu-zoom", 1),
      },
      {
        id: "markdown-zoom-out",
        label: "Zoom Out",
        accelerator: "CmdOrCtrl+-",
        click: () => mainWindow?.webContents.send("menu-zoom", -1),
      },
      {
        id: "markdown-zoom-reset",
        label: "Actual Size",
        accelerator: "CmdOrCtrl+0",
        click: () => mainWindow?.webContents.send("menu-zoom", 0),
      },
      {
        id: "markdown-page-wider",
        label: "Wider Page",
        accelerator: "Alt+CmdOrCtrl+]",
        click: () => mainWindow?.webContents.send("menu-page-width", 1),
      },
      {
        id: "markdown-page-narrower",
        label: "Narrower Page",
        accelerator: "Alt+CmdOrCtrl+[",
        click: () => mainWindow?.webContents.send("menu-page-width", -1),
      },
      { type: "separator" },
      {
        label: "Command Palette…",
        accelerator: "CmdOrCtrl+K",
        click: () => mainWindow?.webContents.send("menu-command-palette"),
      },
      {
        label: "Theme…",
        click: () => mainWindow?.webContents.send("menu-theme"),
      },
      {
        label: "Keyboard Shortcuts",
        accelerator: "CmdOrCtrl+/",
        click: () => mainWindow?.webContents.send("menu-shortcuts"),
      },
      {
        id: "markdown-statistics",
        label: "Statistics",
        accelerator: "CmdOrCtrl+Shift+I",
        click: () => mainWindow?.webContents.send("toggle-stats"),
      },
      { type: "separator" },
      { role: "togglefullscreen" },
      ...(isDev ? [{ type: "separator" }, { role: "toggleDevTools" }] : []),
    ],
  },
  {
    label: "Window",
    submenu: [
      { role: "minimize" },
      // `zoom` and `front` are macOS window roles; on Windows they render as
      // dead entries.
      ...(isMac ? [{ role: "zoom" }, { type: "separator" }, { role: "front" }] : []),
    ],
  },
  {
    role: "help",
    submenu: [
      {
        label: crashLogMenuLabel,
        click: () => revealCrashLog(),
      },
    ],
  },
];

// Deep links (markie://…) — used by the Google OAuth callback.
// macOS delivers these via the open-url event below.
if (!isDesktopPreview && process.env.MARKIE_E2E !== "1") {
  // An AppImage has no desktop entry until it writes one, and on Linux
  // setAsDefaultProtocolClient points markie:// at markie.desktop, so the entry
  // has to exist first. See linux-desktop.js; the deb installs its own.
  if (process.platform === "linux" && app.isPackaged && !preflightMode) {
    try {
      const { ensureAppImageIntegration } = require("./linux-desktop");
      ensureAppImageIntegration({
        version: app.getVersion(),
        run: (command, args) => {
          try {
            require("child_process").spawn(command, args, { stdio: "ignore", detached: true }).on("error", () => {}).unref();
          } catch {
            // The tool is missing; the entry is still read on the next scan.
          }
        },
      });
    } catch (err) {
      logCrash("linux-desktop-integration-failed", err);
    }
  }
  app.setAsDefaultProtocolClient("markie");
}
app.on("open-url", (event, url) => {
  event.preventDefault();
  deliverDeepLink(url);
});

// A check run that opens a shared document (scripts/shared-viewer-check.mjs)
// lands it in Downloads. macOS resolves Downloads from the account, not from
// $HOME, so a throwaway home alone still wrote into the developer's real folder.
if (process.env.MARKIE_E2E === "1" && process.env.MARKIE_E2E_DOWNLOADS) {
  app.setPath("downloads", process.env.MARKIE_E2E_DOWNLOADS);
}

// Single instance: a second launch (e.g. the OS opening markie:// on
// Windows/Linux, or a double-clicked file) hands its argv to the running
// instance instead of starting a rival process that would steal the deep link.
const gotLock =process.env.MARKIE_E2E === "1" || app.requestSingleInstanceLock();
if (!gotLock) {
  app.quit();
} else {
  app.on("second-instance", (_event, argv) => {
    if (!privateRelease.authorized()) { mainWindow?.show(); return; }
    const link = findDeepLinkArg(argv);
    if (link) {
      deliverDeepLink(link);
      return;
    }
    const file = findOpenableLaunchFile(argv);
    if (file && documentsWorkspaceActive() && queueNativeDocumentOpen(file, { includeClassic: true })) return;
    if (file && rendererReady && mainWindow && !mainWindow.isDestroyed()) {
      const payload = readFilePayload(file, { grant: true });
      if (payload) mainWindow.webContents.send("file-opened", payload);
    } else if (file) {
      pendingFilePath = file;
    } else {
      const nativeFile = findNativeDocumentLaunchFile(argv);
      if (nativeFile) queueNativeDocumentOpen(nativeFile);
    }
    if (mainWindow && !mainWindow.isDestroyed()) {
      if (mainWindow.isMinimized()) mainWindow.restore();
      mainWindow.show();
      mainWindow.focus();
    }
  });

  app.whenReady().then(async () => {
    if (privateReleaseConfig) {
      await privateRelease.authorize(undefined, { enroll: false });
      setInterval(() => { void privateRelease.authorize(undefined, { enroll: false }); }, 30_000).unref();
    }
    registerProtocol();
    registerAssetProtocol();
    setupCSP();
    Menu.setApplicationMenu(Menu.buildFromTemplate(documentMenu.install(template)));
    // The menu is built after the first file may already have been opened.
    refreshRevertMenuItem();
    createWindow();
    startCrashReports();
    setupAutoUpdate();
    seedWorkspaceExamples();
    startAgentBridge();

    app.on("activate", () => {
      if (BrowserWindow.getAllWindows().length === 0) {
        createWindow();
      }
    });
  });
}

// Flush the SQLite registry handle + kill PTYs deterministically before exit.
app.on("will-quit", () => {
  try {
    agentBridge?.stop();
  } catch {
    // best effort
  }
  try {
    stopLiveDocsPreviewNow();
  } catch {
    // best effort
  }
  try {
    closeLiveDocsProjectNow();
  } catch {
    // best effort
  }
  try {
    require("./terminal").killAll();
  } catch {
    // best effort
  }
  try {
    require("./registry").close();
  } catch {
    // best effort
  }
});

// The main process's last synchronous moment, for an exit that skipped
// will-quit. Signals only; the preview's watchdog does the rest.
process.on("exit", () => {
  try { liveDocsRunner.stopNow(); } catch { /* best effort */ }
  // Any exit that runs JavaScript is not a native crash.
  try { _crashReporter?.endSession(); } catch { /* best effort */ }
});

app.on("window-all-closed", () => {
  // The poll keeps a live handle; without this, packaging smokes and quit on
  // win32/linux can hold the process open past teardown.
  stopWatchingOpenFile();
  if (process.platform !== "darwin") {
    app.quit();
  }
});

app.on("before-quit", () => {
  quitRequested = true;
  try { secretClipboard.clearNow(); } catch { /* best effort */ }
  stopWatchingOpenFile();
});

// Handle file open via Finder "open with" / double-click.
// Before the renderer is ready, queue the path; it is delivered via
// the get-initial-file handshake when the renderer mounts.
app.on("open-file", (event, filePath) => {
  event.preventDefault();
  if (!privateRelease.authorized()) return;
  if (!preflightMode && documentsWorkspaceActive() && queueNativeDocumentOpen(filePath, { includeClassic: true })) return;
  if (!preflightMode && !OPENABLE.test(filePath) && queueNativeDocumentOpen(filePath)) return;
  if (rendererReady && mainWindow && !mainWindow.isDestroyed()) {
    const payload = readFilePayload(filePath, { grant: true });
    if (payload) mainWindow.webContents.send("file-opened", payload);
  } else {
    pendingFilePath = filePath;
    if (!mainWindow && app.isReady()) {
      // Re-opened from Finder while dock-alive with all windows closed
      createWindow();
    }
  }
  // macOS activates Markie for the open but leaves a minimized window in the
  // Dock, so the file opened out of sight. Bring it back, as every other open
  // path does.
  if (mainWindow && !mainWindow.isDestroyed()) {
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
  }
});
