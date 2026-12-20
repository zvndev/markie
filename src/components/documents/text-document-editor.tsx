import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { DocumentCommandTarget } from "@/lib/document-commands";
import type { Editor } from "@tiptap/react";
import type { DocumentSession } from "@/lib/document-session";
import { CsvTable, type CsvView } from "@/components/csv-table/csv-table";
import { DocToolbar } from "@/components/doc-toolbar";
import { FormattingToolbar } from "@/components/formatting-toolbar";
import { appearanceVars, clampFontSize, DEFAULT_APPEARANCE, fontStack, type DocAppearance } from "@/lib/doc-appearance";
import type { FormattingAction } from "@/lib/format-controls";
import { readDocumentZoom, writeDocumentZoom, zoomForCommand, ZOOM_COMMANDS } from "@/lib/document-zoom";
import { SourceEditor } from "@/components/source-editor";
import type { SourceHandle } from "@/lib/source-handle";

const RichView = lazy(() => import("@/components/rich-view").then((module) => ({ default: module.RichView })));
const TEXT_ACTIONS: readonly FormattingAction[] = ["undo", "redo"];
const MARKDOWN_ACTIONS: readonly FormattingAction[] = ["undo", "redo", "bold", "italic", "bullet"];
const INLINE_CONTROL = "h-7 px-1.5 rounded flex items-center justify-center shrink-0 text-[11px] text-muted hover:text-foreground hover:bg-accent/40 disabled:opacity-35";
interface TextDocumentEditorProps {
  session: DocumentSession;
  readOnly?: boolean;
  onChange: (text: string) => void;
  onRestoreText?: (text: string) => void;
  onFlushReady: (flush: (() => string | null) | null) => void;
  onCommandsReady?: (target: DocumentCommandTarget | null) => void;
  /** Keeps source history and the shared toolbar mounted while a format adds its own preview. */
  renderSource?: (source: ReactNode) => ReactNode;
  /** A preview-owning format can reveal the source before its find controls select text. */
  onFindRequested?: () => void;
  /** Reveal retained source before a toolbar operation changes it. */
  onSourceEditRequested?: () => void;
  /**
   * Edit the source in CodeMirror instead of the plain textarea (the .wd
   * source under Live Docs, super-nightly). Undo and redo then use
   * CodeMirror's own history, which also records toolbar edits, so the
   * toolbar, the menu and the keyboard agree.
   */
  codeSource?: boolean;
}
export function TextDocumentEditor({ session, readOnly, onChange, onRestoreText, onFlushReady, onCommandsReady, renderSource, onFindRequested, onSourceEditRequested, codeSource = false }: TextDocumentEditorProps) {
  const host = useRef<HTMLDivElement>(null);
  const [mode, setMode] = useState<"source" | "rich">("source");
  const [editor, setEditor] = useState<Editor | null>(null);
  const [appearance, setAppearance] = useState<DocAppearance>(() => ({ ...DEFAULT_APPEARANCE, fontFamily: "mono", fontSize: 14, zoom: readDocumentZoom() }));
  // A CSV opens as its table; the same file as text is one switch away.
  const [csvView, setCsvView] = useState<CsvView>("table");
  const [findOpen, setFindOpen] = useState(false), [query, setQuery] = useState(""), [replacement, setReplacement] = useState("");
  const findField = useRef<HTMLInputElement>(null);
  const textarea = useRef<HTMLTextAreaElement>(null);
  const sourceHandle = useRef<SourceHandle | null>(null);
  const registerSourceHandle = useCallback((handle: SourceHandle | null) => { sourceHandle.current = handle; }, []);
  // One view of the source for the toolbar and find, whichever editor holds it.
  const readSource = (): { value: string; start: number; end: number } | null => {
    if (codeSource) {
      const handle = sourceHandle.current, range = handle?.selection?.();
      return handle && range ? { value: handle.findTarget().text(), start: range.from, end: range.to } : null;
    }
    const field = textarea.current;
    return field ? { value: field.value, start: field.selectionStart, end: field.selectionEnd } : null;
  };
  const selectSource = (start: number, end: number) => {
    if (codeSource) { sourceHandle.current?.select?.(start, end); return; }
    const field = textarea.current;
    if (!field) return;
    field.focus(); field.setSelectionRange(start, end);
  };
  const localFlush = useRef<(() => string | null) | null>(null);
  const undoHistory = useRef<string[]>([]), redoHistory = useRef<string[]>([]);
  const remember = (history: string[], text: string) => {
    history.push(text); let size = history.reduce((sum, value) => sum + value.length, 0);
    while (history.length > 100 || (history.length > 1 && size > 4 * 1024 * 1024)) size -= history.shift()!.length;
  };
  const applyText = (text: string) => {
    if (readOnly || host.current?.closest("[inert]")) return;
    if (text.replace(/\r\n?/g, "\n") === session.text.replace(/\r\n?/g, "\n")) return;
    onSourceEditRequested?.();
    if (!codeSource) { remember(undoHistory.current, session.text); redoHistory.current = []; }
    onChange(text);
  };
  // The table hands back the whole file with only the edited cells rewritten,
  // so it is stored as it is: no line ending is worked out again.
  const applyTable = (text: string) => {
    if (readOnly || host.current?.closest("[inert]") || text === session.text) return;
    remember(undoHistory.current, session.text); redoHistory.current = [];
    (onRestoreText ?? onChange)(text);
  };
  useEffect(() => writeDocumentZoom(appearance.zoom), [appearance.zoom]);
  const undo = () => {
    if (codeSource) { onSourceEditRequested?.(); sourceHandle.current?.undo(); return; }
    const text = undoHistory.current.pop(); if (text !== undefined) { onSourceEditRequested?.(); remember(redoHistory.current, session.text); (onRestoreText ?? onChange)(text); }
  };
  const redo = () => {
    if (codeSource) { onSourceEditRequested?.(); sourceHandle.current?.redo(); return; }
    const text = redoHistory.current.pop(); if (text !== undefined) { onSourceEditRequested?.(); remember(undoHistory.current, session.text); (onRestoreText ?? onChange)(text); }
  };
  const markdown = session.format === "markdown";
  const markdownSource = markdown || session.format === "darkmown";
  const wrap = (before: string, after = "") => {
    const field = readSource();
    if (!field || readOnly) return;
    const { value, start, end } = field;
    applyText(value.slice(0, start) + before + value.slice(start, end) + after + value.slice(end));
    requestAnimationFrame(() => selectSource(start + before.length, end + before.length));
  };
  const setSourceStyle = (style: string) => {
    const field = readSource();
    if (!field || readOnly || host.current?.closest("[inert]")) return;
    if (style === "code") { wrap("```\n", "\n```"); return; }
    const prefix = style === "quote" ? "> " : /^h[1-3]$/.test(style) ? `${"#".repeat(Number(style[1]))} ` : "";
    const start = field.value.lastIndexOf("\n", field.start - 1) + 1;
    const endOfLine = field.value.indexOf("\n", field.end);
    const end = endOfLine < 0 ? field.value.length : endOfLine;
    const replacement = field.value.slice(start, end).split("\n").map((line) => prefix + line.replace(/^(?:#{1,6}\s+|>\s+)/, "")).join("\n");
    applyText(field.value.slice(0, start) + replacement + field.value.slice(end));
    requestAnimationFrame(() => selectSource(start, start + replacement.length));
  };
  const beforeRich = useRef<string | null>(null);
  const switchMode = (next: "source" | "rich") => {
    if (next === mode) return;
    const pending = localFlush.current?.();
    if (pending !== null && pending !== undefined) onChange(pending);
    // The rich editor owns its own undo while mounted. From source, the
    // entire rich editing session is a single undoable change.
    if (next === "rich") beforeRich.current = session.text;
    else {
      if (beforeRich.current !== null && beforeRich.current !== (pending ?? session.text)) {
        remember(undoHistory.current, beforeRich.current);
        redoHistory.current = [];
      }
      beforeRich.current = null;
    }
    onFlushReady(null); localFlush.current = null; setMode(next);
  };
  const csv = session.format === "csv";
  const source = useMemo(() => session.text.replace(/\r\n?/g, "\n"), [session.text]);
  const matchCount = useMemo(() => {
    if (!query || !findOpen) return 0;
    let count = 0;
    for (let at = source.indexOf(query); at >= 0; at = source.indexOf(query, at + query.length)) count++;
    return count;
  }, [source, query, findOpen]);
  const openFind = () => { onFindRequested?.(); if (mode === "rich") switchMode("source"); if (csv) setCsvView("text"); setFindOpen(true); requestAnimationFrame(() => findField.current?.focus()); };
  const findNext = () => {
    const field = readSource();
    if (!field || !query) return;
    let offset = field.value.indexOf(query, field.end);
    if (offset < 0) offset = field.value.indexOf(query);
    if (offset >= 0) selectSource(offset, offset + query.length);
  };
  const actions = useRef({ undo, redo, openFind, readOnly, mode, editor });
  actions.current = { undo, redo, openFind, readOnly, mode, editor };
  const richReady = !!editor && !editor.isDestroyed && editor.isEditable;
  const canUndo = codeSource || undoHistory.current.length > 0, canRedo = codeSource || redoHistory.current.length > 0;
  const enabledKey = ["find", ...ZOOM_COMMANDS, ...(!readOnly && (mode === "rich" ? richReady : canUndo) ? ["undo"] : []), ...(!readOnly && (mode === "rich" ? richReady : canRedo) ? ["redo"] : [])].join("|");
  const execute = useCallback((command: string) => {
    if (!host.current || host.current.closest("[inert]")) return;
    const current = actions.current;
    if (command === "find") { current.openFind(); return; }
    if ((ZOOM_COMMANDS as readonly string[]).includes(command)) { setAppearance((previous) => ({ ...previous, zoom: zoomForCommand(previous.zoom, command) ?? previous.zoom })); return; }
    if (current.readOnly) return;
    if (current.mode === "rich" && (!current.editor || current.editor.isDestroyed || !current.editor.isEditable)) return;
    if (command === "undo") { if (current.mode === "rich") current.editor?.chain().focus().undo().run(); else current.undo(); }
    else if (command === "redo") { if (current.mode === "rich") current.editor?.chain().focus().redo().run(); else current.redo(); }
  }, []);
  useEffect(() => { onCommandsReady?.({ enabledCommands: enabledKey.split("|"), execute }); return () => onCommandsReady?.(null); }, [onCommandsReady, enabledKey, execute]);
  const startControls = <>
    {markdown ? <>
      <button type="button" className={INLINE_CONTROL} aria-pressed={mode === "source"} onClick={() => switchMode("source")}>Source</button>
      <button type="button" className={INLINE_CONTROL} aria-pressed={mode === "rich"} onClick={() => switchMode("rich")}>Rich view</button>
      <button type="button" className={INLINE_CONTROL} disabled={readOnly} onClick={() => {
        if (host.current?.closest("[inert]") || readOnly) return;
        if (mode === "rich") editor?.chain().focus().insertTable({ rows: 3, cols: 2, withHeaderRow: true }).run();
        else wrap("\n| Column 1 | Column 2 |\n| --- | --- |\n|  |  |\n");
      }}>Table</button>
    </> : <span className="text-[11px] text-muted shrink-0">{session.format === "darkmown" ? "Darkmown · Source" : csv ? `CSV · ${csvView === "table" ? "Table" : "Text"}` : `${session.format.toUpperCase()} · Literal text`}</span>}
    <button type="button" className={INLINE_CONTROL} aria-expanded={findOpen} onClick={() => findOpen ? setFindOpen(false) : openFind()}>Find</button>
    <span className="docs-text-encoding shrink-0" style={{ marginLeft: 0 }}>{session.textMetadata?.encoding.toUpperCase()}{session.textMetadata?.bom ? " BOM" : ""} · {session.textMetadata?.newline.toUpperCase()}</span>
  </>;
  const formatSource = (action: FormattingAction) => {
    if (host.current?.closest("[inert]") || readOnly) return;
    if (action === "undo" || action === "redo") { execute(action); return; }
    if (!markdownSource) return;
    if (action === "bold") wrap("**", "**");
    else if (action === "italic") wrap("_", "_");
    else if (action === "bullet") wrap("- ");
  };
  const sourceField = codeSource ? <div className="docs-code-source" style={{ fontSize: appearance.fontSize * appearance.zoom }} data-document-code-source>
    <SourceEditor value={source} onChange={applyText} readOnly={readOnly} onReady={registerSourceHandle} />
  </div> : <textarea ref={textarea} className="docs-textarea" style={{ fontFamily: fontStack(appearance.fontFamily), fontSize: appearance.fontSize * appearance.zoom }} aria-label="Document text" data-document-text-editor spellCheck={session.format === "text" || markdownSource} value={source} onChange={(event) => applyText(event.target.value)} readOnly={readOnly} placeholder={markdownSource ? "Start writing in Markdown…" : "Start writing…"} />;
  return <div ref={host} className="docs-text-host" style={appearanceVars(appearance)} onKeyDown={(event) => {
    if (host.current?.closest("[inert]")) return;
    if (!(event.ctrlKey || event.metaKey)) return;
    if (event.key.toLowerCase() === "f") { event.preventDefault(); openFind(); }
    else if (event.key.toLowerCase() === "z" && event.target === textarea.current && !readOnly) {
      if (event.shiftKey && redoHistory.current.length) { event.preventDefault(); redo(); }
      else if (!event.shiftKey && undoHistory.current.length) { event.preventDefault(); undo(); }
    }
  }}>
    {markdown && mode === "rich" ? <DocToolbar editor={editor} appearance={appearance} onAppearance={setAppearance} canEdit={!readOnly} startControls={startControls} /> : <FormattingToolbar
      state={{ canUndo, canRedo }}
      canEdit={!readOnly} appearance={appearance} onAppearance={setAppearance}
      currentStyle="paragraph" currentFont={appearance.fontFamily} selecting={false} currentSize={appearance.fontSize}
      onFont={(fontFamily) => setAppearance((current) => ({ ...current, fontFamily }))}
      onSize={(size) => setAppearance((current) => ({ ...current, fontSize: clampFontSize(size) }))}
      onStyle={setSourceStyle} onAction={formatSource} supportedActions={markdownSource ? MARKDOWN_ACTIONS : TEXT_ACTIONS}
      showStyleControls={markdownSource} showWidthControls={false} startControls={startControls}
    />}
    {findOpen ? <div className="docs-find-tools docs-text-find" role="search" aria-label="Find document text" onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); setFindOpen(false); if (codeSource) sourceHandle.current?.focus(); else textarea.current?.focus(); } else if (event.key === "Enter") { event.preventDefault(); findNext(); } }}><label>Find in source<input ref={findField} aria-label="Find document text" value={query} placeholder="Case-sensitive text" onChange={(event) => setQuery(event.target.value)} /></label><button type="button" disabled={!matchCount} onClick={findNext}>Find next</button><label>Replace with<input aria-label="Replace document text with" value={replacement} onChange={(event) => setReplacement(event.target.value)} /></label><button type="button" disabled={readOnly || !matchCount} onClick={() => applyText(source.replaceAll(query, () => replacement))}>Replace all</button><span role="status">{matchCount} matches</span><button type="button" aria-label="Close find" onClick={() => setFindOpen(false)}>×</button></div> : null}
    {markdown && mode === "rich" ? <Suspense fallback={<p className="docs-loading">Loading rich editor…</p>}><RichView value={session.text} onChange={onChange} readOnly={readOnly} onEditorReady={setEditor} onFlushReady={(flush) => { localFlush.current = flush; onFlushReady(flush); }} /></Suspense> : csv ? <CsvTable key={session.epoch} text={session.text} name={session.name} readOnly={readOnly} onChange={applyTable} onHistory={execute} view={csvView} onViewChange={setCsvView} zoom={appearance.zoom} renderText={() => sourceField} /> : renderSource ? renderSource(sourceField) : sourceField}
  </div>;
}
