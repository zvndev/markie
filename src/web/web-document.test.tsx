import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// The web editor around a cloud document: its pictures are read where the
// read view reads them, the Share dialog warns only about files Markie Cloud
// does not hold, and on a phone-width screen what doesn't fit the bar is in
// the "…" menu rather than off the page.
const API = "https://docs.example.test";

const cloud = vi.hoisted(() => ({ saveTextDoc: vi.fn(), savePlatformDoc: vi.fn(), platformClient: vi.fn(), listCloudDocuments: vi.fn(), openTextDoc: vi.fn(), openPlatformDoc: vi.fn(), missingDocAssets: vi.fn() }));
vi.mock("./cloud", async (original) => ({ ...(await original<typeof import("./cloud")>()), ...cloud }));

const shareProps = vi.hoisted(() => ({ last: null as Record<string, unknown> | null }));
vi.mock("@/components/share-dialog", () => ({
  ShareDialog: (props: Record<string, unknown>) => { shareProps.last = props; return <div role="dialog" aria-label="Share" />; },
}));
vi.mock("@/components/source-editor", () => ({
  SourceEditor: ({ value, onChange }: { value: string; onChange: (text: string) => void }) =>
    <textarea aria-label="Document" value={value} onChange={(event) => onChange(event.target.value)} />,
}));
vi.mock("@/components/rich-view", () => ({
  RichView: ({ onFlushReady }: { onFlushReady: (flush: () => string | null) => void }) =>
    <button onClick={() => onFlushReady(() => "pending rich text")}>Type rich text</button>,
}));
vi.mock("@/components/documents/word-document-editor", () => ({ WordDocumentEditor: () => null }));
vi.mock("@/components/doc-toolbar", () => ({ DocToolbar: () => null }));
vi.mock("@/components/section-rail", () => ({ RichSectionRail: () => null }));
vi.mock("@/lib/use-rich-safety", () => ({
  useRichSafety: () => ({ assess: () => {}, armed: true, blocked: false, preparing: false, risks: [], override: () => {} }),
}));

const { resolveAssetSrc } = await import("@/lib/asset-url");
const auth = await import("@/lib/auth-client");
const { WebDocument } = await import("./web-document");

const { WebRoot } = await import("./web-root");
const { CloudConflictError, SessionEndedError } = await import("./cloud");
const USER = { id: "u1", email: "owner@example.test", name: "Owner" };
const MD = "# Report\n\n![Chart](img/chart.png)\n\n![Gone](img/gone.png)\n";

beforeEach(() => {
  vi.clearAllMocks();
  cloud.listCloudDocuments.mockResolvedValue({ docs: [], errors: [] });
  cloud.savePlatformDoc.mockResolvedValue({ id: "doc-1", version: 6 });
  cloud.saveTextDoc.mockResolvedValue({ version: 3 });
  auth.startWebSession(API, "tok_abcdefghijklmnop");
  vi.spyOn(auth.sharesClient, "list").mockResolvedValue([]);
  cloud.openTextDoc.mockResolvedValue({ store: "docs", id: "doc-1", name: "Report.md", content: MD, version: 2, role: "owner" });
  cloud.missingDocAssets.mockResolvedValue(["img/gone.png"]);
  shareProps.last = null;
});
afterEach(() => { cleanup(); vi.useRealTimers(); vi.restoreAllMocks(); window.history.replaceState(null, "", "/"); });

function open(extra: Partial<React.ComponentProps<typeof WebDocument>> = {}) {
  return render(<WebDocument id="doc-1" user={USER} onLibrary={() => {}} onOpen={() => {}} onSessionEnded={() => {}} onView={() => {}} onHideBar={() => {}} {...extra} />);
}

const bytes = (text: string) => new Uint8Array(new TextEncoder().encode(text));
function platform(name = "Notes.txt", original = bytes("original"), older = bytes("older")) {
  cloud.openTextDoc.mockResolvedValue(null);
  cloud.openPlatformDoc.mockResolvedValue({ name, version: 5, role: "owner", bytes: original });
  const decode = vi.fn().mockResolvedValue({ snapshot: { id: "doc-1", version: 2, name }, bytes: older });
  cloud.platformClient.mockReturnValue({ call: vi.fn().mockResolvedValue({ history: [{ version: 2, updatedAt: 0 }] }), decode });
  return decode;
}
const edit = (value: string) => fireEvent.change(screen.getByLabelText("Document"), { target: { value } });
const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
async function bringBack() {
  click("Document menu");
  fireEvent.click(screen.getByText("Version history…"));
  fireEvent.click(await screen.findByText("Bring back"));
}

describe("web save boundaries", () => {
  it("rechecks the newly mounted rich pane when a Source save finishes", async () => {
    let finish!: () => void;
    const onLibrary = vi.fn();
    cloud.saveTextDoc.mockImplementationOnce(() => new Promise((resolve) => { finish = () => resolve({ version: 3 }); }));
    open({ onLibrary });
    await screen.findByText("Report.md");
    click("Source");
    edit("first");
    click("Back to documents");
    click("Rich");
    click("Type rich text");
    await act(async () => finish());
    expect(onLibrary).not.toHaveBeenCalled();
    click("Source");
    expect(screen.getByDisplayValue("pending rich text")).toBeTruthy();
  });

  it("keeps the editor inert during history and lets a failed preview retry", async () => {
    platform().mockRejectedValueOnce(new Error("offline"));
    open();
    await screen.findByText("Notes.txt");
    await bringBack();
    await screen.findByRole("alert");
    expect(screen.getByLabelText("Document").closest("[inert]")).toBeTruthy();
    click("Bring back");
    await screen.findByText("older");
    click("Cancel");
    expect(screen.getByLabelText("Document").closest("[inert]")).toBeNull();
  });

  it.each(["toolbar", "menu"])("settles rich input before Source via the %s and immediate Back", async (control) => {
    const onLibrary = vi.fn();
    open({ onLibrary });
    await screen.findByText("Report.md");
    click("Type rich text");
    if (control === "menu") {
      click("Document menu");
      fireEvent.click(screen.getByRole("menuitemradio", { name: "Source" }));
    } else click("Source");
    expect(screen.getByDisplayValue("pending rich text")).toBeTruthy();
    click("Back to documents");
    await waitFor(() => expect(onLibrary).toHaveBeenCalledOnce());
    expect(cloud.saveTextDoc).toHaveBeenCalledWith(expect.objectContaining({ content: "pending rich text", baseVersion: 2 }));
  });

  it("saves an active rename on browser Back without blur or Enter", async () => {
    platform();
    window.history.replaceState(null, "", "/app");
    window.history.pushState(null, "", "/app/d/doc-1");
    render(<WebRoot user={USER} apiOrigin={API} />);
    fireEvent.click(await screen.findByText("Notes.txt"));
    const input = screen.getByLabelText("Document name");
    fireEvent.change(input, { target: { value: "Renamed" } });
    expect(document.activeElement).toBe(input);
    window.history.back();
    await screen.findByRole("main", { name: "Your documents" });
    expect(cloud.savePlatformDoc).toHaveBeenCalledWith(expect.objectContaining({ name: "Renamed.txt", baseVersion: 5 }));
  });

  it("downloads the untouched text bytes and preserves its BOM and CRLF after editing", async () => {
    const original = bytes("\ufeffa\r\nb\r\n");
    platform("Notes.txt", original);
    open();
    await screen.findByText("Notes.txt");
    const download = vi.fn<(blob: Blob) => string>().mockReturnValue("blob:original");
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    vi.stubGlobal("URL", class extends URL { static createObjectURL = download; static revokeObjectURL = vi.fn(); });
    try {
      for (const expected of [original, bytes("\ufeffc\r\nd\r\n")]) {
        if (expected !== original) edit("c\nd\n");
        click("Export");
        await act(async () => { fireEvent.click(screen.getByText("Original (.txt)")); });
        const blob = download.mock.lastCall![0];
        const reader = new FileReader();
        const result = new Promise<ArrayBuffer>((resolve) => { reader.onload = () => resolve(reader.result as ArrayBuffer); });
        reader.readAsArrayBuffer(blob);
        expect(new Uint8Array(await result)).toEqual(expected);
      }
    } finally { vi.unstubAllGlobals(); }
  });

  it("requires explicit confirmation to discard after a failed save", async () => {
    platform();
    cloud.savePlatformDoc.mockRejectedValueOnce(new Error("offline"));
    const confirm = vi.spyOn(window, "confirm").mockReturnValueOnce(false).mockReturnValueOnce(true);
    open();
    await screen.findByText("Notes.txt");
    edit("draft");
    click("Back to documents");
    await screen.findByText("offline");
    click("Discard changes");
    expect(screen.getByDisplayValue("draft")).toBeTruthy();
    click("Discard changes");
    await screen.findByDisplayValue("original");
    expect(confirm).toHaveBeenCalledTimes(2);
  });

  it("flushes rich text on immediate Back", async () => {
    const onLibrary = vi.fn();
    open({ onLibrary });
    await screen.findByText("Report.md");
    click("Type rich text");
    click("Back to documents");
    await waitFor(() => expect(onLibrary).toHaveBeenCalledOnce());
    expect(cloud.saveTextDoc).toHaveBeenCalledWith(expect.objectContaining({ content: "pending rich text", baseVersion: 2 }));
  });

  it("keeps a later edit visible during a slow Back save", async () => {
    platform();
    const onLibrary = vi.fn();
    let finish!: () => void;
    cloud.savePlatformDoc.mockImplementationOnce(() => new Promise((resolve) => { finish = () => resolve({ version: 6 }); }));
    open({ onLibrary });
    await screen.findByText("Notes.txt");
    edit("first");
    click("Back to documents");
    edit("second");
    await act(async () => finish());
    expect(onLibrary).not.toHaveBeenCalled();
    expect(screen.getByDisplayValue("second")).toBeTruthy();
    click("Back to documents");
    await waitFor(() => expect(onLibrary).toHaveBeenCalledOnce());
    expect(cloud.savePlatformDoc).toHaveBeenLastCalledWith(expect.objectContaining({ bytes: bytes("second"), baseVersion: 6 }));
  });

  it.each(["/app", "/app/d/doc-2", "/d/doc-1"])("holds a failed pop to %s in the editor", async (path) => {
    platform();
    cloud.savePlatformDoc.mockRejectedValueOnce(new Error("offline"));
    window.history.replaceState(null, "", "/app/d/doc-1");
    render(<WebRoot user={USER} apiOrigin={API} />);
    await screen.findByText("Notes.txt");
    edit("offline draft");
    window.history.pushState(null, "", path);
    fireEvent(window, new PopStateEvent("popstate"));
    await screen.findByText("offline");
    expect(window.location.pathname).toBe("/app/d/doc-1");
    expect(screen.getByDisplayValue("offline draft")).toBeTruthy();
  });

  it("blocks New on an expired session and allows explicit retry", async () => {
    platform();
    cloud.savePlatformDoc.mockRejectedValueOnce(new SessionEndedError());
    window.history.replaceState(null, "", "/app/d/doc-1");
    render(<WebRoot user={USER} apiOrigin={API} />);
    await screen.findByText("Notes.txt");
    edit("keep");
    click("＋ New");
    await screen.findByText("Signed out");
    expect(screen.getByDisplayValue("keep")).toBeTruthy();
    click("Save");
    await screen.findByText("Saved to Markie Cloud");
  });

  it("doesn't sign out when saving fails", async () => {
    const { authStore } = await import("@/lib/auth-store");
    const signOut = vi.spyOn(authStore, "signOut").mockResolvedValue(undefined);
    platform();
    cloud.savePlatformDoc.mockRejectedValueOnce(new Error("offline"));
    window.history.replaceState(null, "", "/app/d/doc-1");
    render(<WebRoot user={USER} apiOrigin={API} />);
    await screen.findByText("Notes.txt");
    edit("keep");
    click("Account and appearance");
    fireEvent.click(screen.getByText("Sign out"));
    await screen.findByText("offline");
    expect(signOut).not.toHaveBeenCalled();
    expect(screen.getByDisplayValue("keep")).toBeTruthy();
  });

  it("flushes on browser Back and reopens on Forward", async () => {
    platform();
    window.history.replaceState(null, "", "/app");
    window.history.pushState(null, "", "/app/d/doc-1");
    render(<WebRoot user={USER} apiOrigin={API} />);
    await screen.findByText("Notes.txt");
    edit("keep");
    window.history.back();
    await screen.findByRole("main", { name: "Your documents" });
    expect(cloud.savePlatformDoc).toHaveBeenCalledWith(expect.objectContaining({ bytes: bytes("keep"), baseVersion: 5 }));
    window.history.forward();
    await screen.findByText("Notes.txt");
    expect(cloud.openPlatformDoc).toHaveBeenCalledTimes(2);
  });

  it("doesn't leave on a late conflict-copy acknowledgment", async () => {
    platform();
    const onOpen = vi.fn();
    let finish!: () => void;
    cloud.savePlatformDoc.mockRejectedValueOnce(new CloudConflictError(6))
      .mockImplementationOnce(() => new Promise((resolve) => { finish = () => resolve({ id: "copy" }); }));
    open({ onOpen });
    await screen.findByText("Notes.txt");
    edit("mine");
    click("Back to documents");
    fireEvent.click(await screen.findByText("Save mine as a copy"));
    edit("later");
    await act(async () => finish());
    expect(onOpen).not.toHaveBeenCalled();
    expect(screen.getByDisplayValue("later")).toBeTruthy();
  });

  it("stages separately for two debounce periods and cancels back to the dirty buffer", async () => {
    platform();
    open();
    await screen.findByText("Notes.txt");
    edit("mine");
    await bringBack();
    await screen.findByText("older");
    vi.useFakeTimers();
    await act(() => vi.advanceTimersByTimeAsync(3200));
    expect(cloud.savePlatformDoc).not.toHaveBeenCalled();
    click("Cancel");
    expect(screen.getByDisplayValue("mine")).toBeTruthy();
    await act(() => vi.advanceTimersByTimeAsync(1600));
    expect(cloud.savePlatformDoc).toHaveBeenCalledWith(expect.objectContaining({ bytes: bytes("mine") }));
  });

  it("ignores history that finishes after Close", async () => {
    let finish!: () => void;
    platform().mockImplementationOnce(() => new Promise((resolve) => { finish = () => resolve({ snapshot: { id: "doc-1", version: 2, name: "Notes.txt" }, bytes: bytes("older") }); }));
    open();
    await screen.findByText("Notes.txt");
    await bringBack();
    await waitFor(() => expect(finish).toBeDefined());
    click("Close");
    await act(async () => finish());
    expect(screen.getByDisplayValue("original")).toBeTruthy();
    expect(screen.queryByText("Save this version")).toBeNull();
  });

  it("saves the staged DOCX bytes exactly once after confirmation", async () => {
    const { createRichDocument, exportRichDocument } = await import("@/lib/office/rich-document");
    const doc = async (text: string) => new Uint8Array(await exportRichDocument(await createRichDocument("docx", text)));
    const older = await doc("older");
    platform("Report.docx", await doc("current"), older);
    open();
    await screen.findByText("Report.docx");
    await bringBack();
    await screen.findByText("older");
    expect(cloud.savePlatformDoc).not.toHaveBeenCalled();
    click("Save this version");
    await waitFor(() => expect(cloud.openPlatformDoc).toHaveBeenCalledTimes(2));
    expect(cloud.savePlatformDoc).toHaveBeenCalledOnce();
    expect(cloud.savePlatformDoc).toHaveBeenCalledWith({ id: "doc-1", name: "Report.docx", bytes: older, baseVersion: 5 });
  });

  it("keeps the original draft when a remote update refuses restore", async () => {
    platform();
    cloud.savePlatformDoc.mockRejectedValueOnce(new CloudConflictError(6));
    open();
    await screen.findByText("Notes.txt");
    edit("mine");
    await bringBack();
    fireEvent.click(await screen.findByText("Save this version"));
    await screen.findByRole("alert");
    expect(cloud.savePlatformDoc).toHaveBeenCalledOnce();
    expect(cloud.savePlatformDoc).toHaveBeenCalledWith({ id: "doc-1", name: "Notes.txt", bytes: bytes("older"), baseVersion: 5 });
    click("Cancel");
    expect(screen.getByDisplayValue("mine")).toBeTruthy();
  });
});

describe("the web editor", () => {
  it("resolves the document's own pictures through its asset route, and stops when it closes", async () => {
    const { unmount } = open();
    await screen.findByText("Report.md");
    // Not /app/d/doc-1/img/chart.png, which is what the page's own address made of it.
    expect(resolveAssetSrc("img/chart.png")).toBe(`${API}/d/doc-1/assets?ref=${encodeURIComponent("img/chart.png")}`);
    unmount();
    expect(resolveAssetSrc("img/chart.png")).toBe("img/chart.png");
  });

  it("warns in Share only about the files Markie Cloud doesn't hold", async () => {
    open();
    await screen.findByText("Report.md");
    fireEvent.click(screen.getByRole("button", { name: "Share" }));
    await waitFor(() => expect(shareProps.last?.missingCloudFiles).toBe(1));
    expect(cloud.missingDocAssets).toHaveBeenCalledWith("doc-1", ["img/chart.png", "img/gone.png"]);
    expect(shareProps.last?.body).toBeUndefined();
  });

  it("keeps Rich and Source and Hide reachable from the menu on a narrow screen", async () => {
    const onHideBar = vi.fn();
    open({ onHideBar });
    await screen.findByText("Report.md");
    // The bar's own copies are hidden below the sm breakpoint...
    expect(screen.getByRole("group", { name: "View" }).className).toMatch(/\bhidden\b.*\bsm:flex\b/);
    expect(document.querySelector("[data-web-bar-hide]")?.className).toMatch(/\bhidden\b.*\bsm:flex\b/);
    // ...and the menu carries them there, and only there.
    fireEvent.click(screen.getByRole("button", { name: "Document menu" }));
    const menu = screen.getByRole("menu");
    const source = within(menu).getByRole("menuitemradio", { name: "Source" });
    expect(source.className).toMatch(/\bsm:hidden\b/);
    expect(within(menu).getByRole("menuitemradio", { name: /Rich view/ }).getAttribute("aria-checked")).toBe("true");
    act(() => { fireEvent.click(source); });
    expect(screen.getByRole("button", { name: "Source", pressed: true })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Document menu" }));
    fireEvent.click(within(screen.getByRole("menu")).getByRole("menuitem", { name: "Hide the bar" }));
    expect(onHideBar).toHaveBeenCalledTimes(1);
  });

  it("offers nothing to edit on a Word, RTF or ODT file Markie keeps read-only", async () => {
    cloud.openTextDoc.mockResolvedValue(null);
    cloud.openPlatformDoc.mockResolvedValue({ name: "Table.rtf", version: 1, role: "owner", bytes: new TextEncoder().encode(String.raw`{\rtf1\ansi A\cell B\cell\row}`) });
    open();
    await screen.findByText("Table.rtf");
    expect(document.querySelector('[data-web-save-state="readonly"]')?.textContent).toBe("View only");
    fireEvent.click(screen.getByRole("button", { name: "Document menu" }));
    expect(within(screen.getByRole("menu")).queryByRole("menuitem", { name: "Rename…" })).toBeNull();
  });
});
