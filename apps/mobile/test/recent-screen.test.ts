// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { ApiError, type ApiClient } from "../src/lib/api";
import { clearRecentCache, RecentScreen } from "../src/screens/recent";

it("searches past the first page without scrolling and sends the boundary id for tied timestamps", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  // jsdom has no layout; model rows extending past the near-end threshold.
  const height = vi.spyOn(Element.prototype, "scrollHeight", "get").mockReturnValue(5000);
  const host = document.createElement("div");
  const root = createRoot(host);
  const updatedAt = "2026-10-25T10:00:00.000Z";
  const row = { store: "docs", kind: "text", updatedAt, origin: { kind: "app" }, format: "text" };
  const recent = vi.fn(async ({ beforeId }: { beforeId?: string }) => beforeId
    ? [{ ...row, id: "z", name: "Needle.txt" }]
    : Array.from({ length: 50 }, (_, i) => ({ ...row, id: "doc" + String(i).padStart(2, "0"), name: "Hay.txt" })));
  const api = {
    origin: "https://example.test", recent, platformRecent: async () => [],
    shareRequests: async () => ({ count: 0 }), sharedByMe: async () => [],
  } as unknown as ApiClient;
  try {
    await act(async () => root.render(createElement(RecentScreen, {
      api, onOpen: vi.fn(), onSettings: vi.fn(), onNew: vi.fn(), onUnauthorized: vi.fn(), refreshKey: 0,
    })));
    expect(recent).toHaveBeenCalledTimes(1);
    const input = host.querySelector("input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "needle");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(recent).toHaveBeenLastCalledWith({ limit: 50, before: updatedAt, beforeId: "doc49" });
    expect(recent).toHaveBeenCalledTimes(2);
    expect(host.textContent).toContain("Needle");
    expect(host.textContent).not.toContain("Hay");
  } finally {
    height.mockRestore();
    act(() => root.unmount());
    clearRecentCache();
    vi.unstubAllGlobals();
  }
});

it.each(["classic", "platform"])("keeps usable rows and retries a failed %s list", async (failed) => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  const root = createRoot(host);
  let retry = false;
  const list = async (store: string, name: string, kind: string) => {
    if (!retry && failed === store) throw new ApiError(413, "Too many documents");
    return [{
      id: "one", store: store === "classic" ? "docs" : "platform", name, kind,
      updatedAt: new Date().toISOString(), origin: { kind: "app" }, format: "text",
    }];
  };
  const api = {
    origin: "https://example.test",
    recent: () => list("classic", "Budget.csv", "csv"),
    platformRecent: () => list("platform", "Memo.docx", "docx"),
    shareRequests: async () => ({ count: 0 }),
    sharedByMe: async () => [],
  } as unknown as ApiClient;
  try {
    await act(async () => root.render(createElement(RecentScreen, {
      api, onOpen: vi.fn(), onSettings: vi.fn(), onNew: vi.fn(), onUnauthorized: vi.fn(), refreshKey: 0,
    })));
    expect(host.textContent).toContain(failed === "classic" ? "Memo.docx" : "Budget.csv");
    expect(host.textContent).not.toContain("No documents yet");
    retry = true;
    await act(async () => host.querySelector<HTMLButtonElement>(".m-inline-error button")!.click());
    expect(host.textContent).not.toContain("Retry");
    expect(host.textContent).toContain("Memo.docx");
    expect(host.textContent).toContain("Budget.csv");
    const csv = Array.from(host.querySelectorAll<HTMLButtonElement>(".m-chip")).find((b) => b.textContent === "CSV");
    await act(async () => csv!.click());
    expect(host.textContent).not.toContain("Memo.docx");
    expect(host.textContent).toContain("Budget.csv");
  } finally {
    act(() => root.unmount());
    clearRecentCache();
    vi.unstubAllGlobals();
  }
});
