// A local Office original or a file from the document platform: Word, Rich Text, OpenDocument, or a
// text file the desktop stored there as a cloud copy. It is read and saved as
// its own format through the desktop's own client (src/lib/document-cloud.ts)
// and drawn by the desktop's own Word editor
// (src/components/documents/word-document-editor.tsx), so a page here looks
// like the page there. A save is a new version of the file's bytes, refused
// when someone saved a newer one first.
import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import { DocumentFormatMark } from "@/components/document-format-mark";
import { classifyDocumentFormat, decodeTextDocument, encodeTextDocument, type DecodedTextDocument } from "@/lib/document-formats";
import type { CloudSnapshot } from "@/lib/document-cloud";
import type { RichDocument } from "@/lib/office/rich-text-types";
import { ApiError, type ApiClient } from "../lib/api";
import { exportDevice, haptics, openExternal } from "../lib/native";
import { platformExportSource, runExport, type ExportSource } from "../lib/export";
import { besideName, LocalFileError, type LocalFiles, type LocalOffice } from "../lib/local-files";
import { decodeIncomingFile, type IncomingFile } from "../lib/incoming-file";
import { kindLabel } from "../lib/docs";
import { platformPeople } from "../lib/share-people";
import type { Tone } from "../lib/theme-mode";
import { Screen } from "../components/screen";
import { MarkdownView } from "../components/markdown-view";
import { DarkmownView } from "../components/darkmown-view";
import { ExportSheet, ShareSheet } from "../components/share-sheet";
import { AlertIcon, PencilIcon, ShareIcon, UserPlusIcon } from "../components/icons";

const WordEditor = lazy(() => import("@/components/documents/word-document-editor").then((module) => ({ default: module.WordDocumentEditor })));

type Body =
  | { kind: "rich"; document: RichDocument }
  | { kind: "text"; text: string; metadata: DecodedTextDocument }
  | { kind: "binary" };

type State =
  | { status: "loading" }
  /** `exportSource` is the file as stored: its bytes, and what it can become (src/lib/export.ts). */
  | { status: "ready"; snapshot: CloudSnapshot | null; local?: LocalOffice; body: Body; exportSource: ExportSource }
  | { status: "error"; message: string };

interface OfficeProps {
  sessionExpired?: boolean;
  local?: LocalOffice;
  files?: LocalFiles;
  onImport?: (file: IncomingFile) => void;
  backGuard?: React.MutableRefObject<(() => void) | null>;
  api: ApiClient;
  id: string;
  initialName?: string;
  backLabel: string;
  tone: Tone;
  me: { email: string; name: string };
  /** Open straight into editing: a document just made on the phone. */
  startEditing?: boolean;
  onBack: () => void;
  onUnauthorized: () => void;
  onChanged: (saved?: LocalOffice) => void;
}

async function bodyFor(name: string, bytes: Uint8Array): Promise<Body> {
  const format = classifyDocumentFormat(name);
  if (format.kind === "docx" || format.kind === "rtf" || format.kind === "odt") {
    const { openRichDocument } = await import("@/lib/office/rich-document");
    return { kind: "rich", document: await openRichDocument(format.kind, bytes) };
  }
  if (format.representation === "text") {
    const metadata = decodeTextDocument(bytes);
    return { kind: "text", text: metadata.text, metadata };
  }
  return { kind: "binary" };
}

function exportSourceFor(name: string, bytes: Uint8Array, body: Body): Promise<ExportSource> {
  return platformExportSource(name, bytes, body.kind === "text" ? { text: body.text } : body.kind === "binary" ? null : { document: body.document });
}

async function bytesFor(body: Body): Promise<Uint8Array | null> {
  if (body.kind === "rich") return (await import("@/lib/office/rich-document")).exportRichDocument(body.document);
  if (body.kind === "text") return encodeTextDocument(body.text, body.metadata);
  return null;
}

export function OfficeScreen({ api, id, initialName, local, files, onImport, backGuard, sessionExpired, backLabel, tone, me, startEditing = false, onBack, onUnauthorized, onChanged }: OfficeProps) {
  const [state, setState] = useState<State>({ status: "loading" });
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState<Body | null>(null);
  const [epoch, setEpoch] = useState(0);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [sharing, setSharing] = useState(false);
  const run = useRef(0);
  const importRun = useRef(0);
  useEffect(() => () => { importRun.current++; }, [local, editing, backGuard]);

  // DocumentCloudClient's errors carry the status the way ApiError does.
  const failed = useCallback((failure: unknown, fallback: string): string => {
    const status = failure instanceof ApiError ? failure.status : (failure as { status?: unknown } | null)?.status;
    if (!local && status === 401) onUnauthorized();
    return failure instanceof Error && failure.message ? failure.message : fallback;
  }, [local, onUnauthorized]);

  const load = useCallback(async () => {
    const current = ++run.current;
    try {
      if (local) {
        const body = { kind: "rich" as const, document: local.office };
        const exportSource = await exportSourceFor(local.name, local.bytes, body);
        if (current === run.current) setState({ status: "ready", snapshot: null, body, local, exportSource });
        return;
      }
      const client = api.platform();
      const response = await client.call(`/documents/${id}`);
      const decoded = await client.decode(response.document);
      if (decoded.snapshot.id !== id) throw new Error("The server sent a different document.");
      const body = await bodyFor(decoded.snapshot.name, decoded.bytes);
      const exportSource = await exportSourceFor(decoded.snapshot.name, decoded.bytes, body);
      if (current !== run.current) return;
      setState({ status: "ready", snapshot: decoded.snapshot, body, exportSource });
      setDraft(null);
      setEpoch((value) => value + 1);
      if (startEditing && body.kind !== "binary" && decoded.snapshot.role !== "viewer" && (body.kind !== "rich" || body.document.canEdit)) setEditing(true);
    } catch (failure) {
      if (current !== run.current) return;
      setState({ status: "error", message: failed(failure, "Couldn't open this document.") });
    }
  }, [api, id, failed, startEditing, local]);
  useEffect(() => { void load(); }, [load]);

  const doc = state.status === "ready" ? state : null;
  const role = doc?.snapshot?.role ?? null;
  // A Word, RTF or ODT file Markie keeps read-only (an RTF with a table, say)
  // refuses every change, so it is not offered for editing, as on the web.
  const canEdit = !!doc && (doc.local ? !!doc.local.hash : role !== "viewer") && doc.body.kind !== "binary" && !(doc.body.kind === "text" && doc.body.metadata.newline === "mixed")
    && !(doc.body.kind === "rich" && !doc.body.document.canEdit);
  const shown = editing && draft ? draft : doc?.body ?? null;
  const dirty = editing && draft !== null;

  const cancelEdit = () => {
    if (dirty && !window.confirm("Discard your changes? They haven't been saved.")) return;
    setEditing(false);
    setDraft(null);
    setError(null);
    setEpoch((value) => value + 1);
  };

  useEffect(() => {
    if (!backGuard || !editing) return;
    const guard = () => { if (!saving) cancelEdit(); };
    backGuard.current = guard;
    return () => { if (backGuard.current === guard) backGuard.current = null; };
  });

  useEffect(() => {
    if (sessionExpired && !editing) onUnauthorized();
  }, [editing, sessionExpired, onUnauthorized]);

  const name = doc?.snapshot?.name ?? doc?.local?.name ?? initialName ?? "Document";
  const saveEdit = async (copy = false) => {
    if (!canEdit || saving || (sessionExpired && !local && !copy)) return;
    if (!doc || !draft) { setEditing(false); return; }
    setSaving(true);
    try {
      if (!copy && doc.local) {
        if (!files || draft.kind !== "rich") throw new Error("This format can't be saved from a phone.");
        const saved = await files.saveOffice(doc.local, draft.document);
        const body = { kind: "rich" as const, document: saved.office };
        setState({ ...doc, local: saved, body, exportSource: await exportSourceFor(name, saved.bytes, body) });
        setEpoch((value) => value + 1);
        onChanged(saved);
      } else {
        const bytes = await bytesFor(draft);
        if (!bytes) throw new Error("This format can't be saved from a phone.");
        if (copy) {
          const source = await exportSourceFor(besideName(name, () => false)!, bytes, draft);
          if (await runExport(source, "file", exportDevice) !== "canceled") haptics.success();
          return;
        }
        if (!doc.snapshot) throw new Error("This document has no cloud version.");
        const snapshot = await api.platform().upload({ name: doc.snapshot.name, bytes }, { id: doc.snapshot.id, version: doc.snapshot.version });
        if (snapshot.id !== id || snapshot.version <= doc.snapshot.version) throw new Error("The server did not confirm this version. Your edits are still here.");
        setState({ status: "ready", snapshot, body: draft, exportSource: await exportSourceFor(snapshot.name, bytes, draft) });
        onChanged();
      }
      haptics.success();
      setError(null);
      setDraft(null);
      setEditing(false);
    } catch (failure) {
      const status = (failure as { status?: unknown })?.status;
      if (!local && status === 401) {
        setError(null);
        onUnauthorized();
        return;
      }
      setError(status === 409 || (failure instanceof LocalFileError && failure.code === "changed")
        ? "The original changed. Your edits are still here. Save a copy before closing."
        : failed(failure, "Couldn't save. Try again."));
    } finally {
      setSaving(false);
    }
  };

  const kind = classifyDocumentFormat(name).kind;
  const title = name.replace(/\.(docx|rtf|odt|doc)$/i, "") || name;

  const actions = doc ? editing ? (
    <button type="button" className="m-nav-text m-nav-text-strong" onClick={() => void saveEdit()} disabled={saving || !dirty || (sessionExpired && !local)}>
      {saving ? <span className="m-spinner m-spinner-small" aria-hidden="true" /> : null}{saving ? "Saving" : "Save"}
    </button>
  ) : (
    <>
      {canEdit ? <button type="button" className="m-nav-icon" aria-label="Edit" onClick={() => { haptics.tap(); setEditing(true); }}><PencilIcon size={22} /></button> : null}
      <button type="button" className="m-nav-icon" aria-label="Share" onClick={() => setSharing(true)}>{role === "owner" ? <UserPlusIcon size={23} /> : <ShareIcon size={23} />}</button>
    </>
  ) : null;

  return (
    <Screen
      title={title}
      back={editing ? undefined : { label: backLabel, onBack }}
      leading={editing ? <button type="button" className="m-nav-text" onClick={cancelEdit} disabled={saving}>Cancel</button> : undefined}
      actions={actions}
      fill={!!shown && (shown.kind === "rich" || (editing && shown.kind === "text"))}
      className="m-office"
    >
      {state.status === "loading" ? <div className="m-editor-wait" role="status"><span className="m-spinner" aria-hidden="true" />Opening…</div> : null}
      {state.status === "error" ? (
        <div className="m-empty" role="alert">
          <AlertIcon size={30} />
          <h2>Couldn&apos;t open this document</h2>
          <p>{state.message}</p>
          <button type="button" className="m-button m-button-secondary" onClick={() => { setState({ status: "loading" }); void load(); }}>Try again</button>
        </div>
      ) : null}
      {doc && shown ? (
        <>
          {!editing ? (
            <div className="m-doc-meta">
              <DocumentFormatMark format={kind === "unsupported" ? "other" : kind} size="sm" />
              <div className="m-doc-meta-text">
                <span className="m-visually-hidden">{name}</span>
                <span className="m-doc-meta-line">
                  <span>{kindLabel({ kind, format: "text" })}</span>
                  {!canEdit ? <span>View only</span> : role === "editor" ? <span>Shared with you</span> : null}
                  {doc.snapshot ? <span>Version {doc.snapshot.version}</span> : <span>On this phone</span>}
                </span>
              </div>
              {doc.local && onImport ? (
                <button type="button" className="m-link-button" onClick={() => {
                  const original = doc.local!;
                  const request = ++importRun.current;
                  void decodeIncomingFile(original.name, original.bytes).then((file) => {
                    if (request === importRun.current) onImport(file);
                  }).catch((failure) => {
                    if (request === importRun.current) setError(failed(failure, "Couldn't import a copy."));
                  });
                }}>Import {kind === "docx" ? "Markdown" : "text"} copy</button>
              ) : null}
            </div>
          ) : null}
          {error || sessionExpired ? (
            <p className="m-editor-error" role="alert">
              {sessionExpired ? (local ? "Your session ended. You can still save locally." : "Your session ended. Save a copy before leaving the editor.") : null}
              {error ? ` ${error} ` : null}
              {dirty ? <button type="button" className="m-link-button" disabled={saving} onClick={() => void saveEdit(true)}>Save a copy</button> : null}
            </p>
          ) : null}
          {shown.kind === "rich" ? (
            <div className="m-office-page" data-tone={tone}>
              <Suspense fallback={<div className="m-editor-wait" role="status"><span className="m-spinner" aria-hidden="true" />Opening the page…</div>}>
                <WordEditor
                  key={epoch}
                  document={shown.document}
                  readOnly={!editing || saving}
                  reading={!editing}
                  onChange={(next: RichDocument) => {
                    if (!editing || saving) return;
                    setDraft({ kind: "rich", document: next });
                  }}
                />
              </Suspense>
            </div>
          ) : null}
          {shown.kind === "text" ? (
            editing ? (
              <textarea
                className="m-editor-text is-code"
                readOnly={saving}
                value={shown.text.replace(/\r\n?/g, "\n")}
                aria-label={`Text of ${title}`}
                onChange={(event) => {
                  const text = event.target.value;
                  const newline = shown.metadata.newline;
                  setDraft({ ...shown, text: newline === "crlf" ? text.replace(/\n/g, "\r\n") : newline === "cr" ? text.replace(/\n/g, "\r") : text });
                }}
              />
            ) : kind === "markdown" ? (
              <MarkdownView content={shown.text} onLink={(href) => { if (href && /^https?:/i.test(href)) void openExternal(href); }} />
            ) : kind === "darkmown" ? (
              <DarkmownView docKey={`p:${id}`} source={shown.text} tone={tone} />
            ) : (
              <pre className="m-text-doc">{shown.text}</pre>
            )
          ) : null}
          {shown.kind === "binary" ? (
            <div className="m-empty">
              <AlertIcon size={30} />
              <h2>Open this one on your computer</h2>
              <p>Older Word files (.doc) open in Markie on your computer. Save it there as .docx to read it here.</p>
            </div>
          ) : null}
        </>
      ) : null}
      {sharing && doc && role !== "owner" ? <ExportSheet title={name} source={doc.exportSource} onClose={() => setSharing(false)} /> : null}
      {sharing && doc && role === "owner" ? (
        <ShareSheet
          title={name}
          people={platformPeople(api, id)}
          canManage={role === "owner"}
          me={me}
          link={null}
          exportSource={doc.exportSource}
          onClose={() => setSharing(false)}
          onUnauthorized={onUnauthorized}
        />
      ) : null}
    </Screen>
  );
}
