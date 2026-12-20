import { act, render, waitFor } from "@testing-library/react";
import type { Editor } from "@tiptap/react";
import { expect, it, vi } from "vitest";
import { RichView } from "@/components/rich-view";
import { SourceEditor } from "@/components/source-editor";
import { findMatches } from "./doc-search";
import { richFindTarget } from "./rich-find";
import type { SourceHandle } from "./source-handle";

it.each(["source", "rich"])("highlights, replaces and undoes the original Unicode range in %s", async (mode) => {
  const value = "İ 😺 猫 e\u0301 𐐀 cat!";
  const source = vi.fn<(handle: SourceHandle | null) => void>();
  const rich = vi.fn<(editor: Editor | null) => void>();
  const view = render(mode === "source"
    ? <SourceEditor value={value} onChange={vi.fn()} onReady={source} />
    : <RichView value={value} onChange={vi.fn()} onEditorReady={rich} />);
  await waitFor(() => expect((mode === "source" ? source : rich).mock.lastCall?.[0]).toBeTruthy());
  const handle = source.mock.lastCall?.[0];
  const editor = rich.mock.lastCall?.[0];
  const target = handle ? handle.findTarget() : richFindTarget(editor!);
  const matches = findMatches(target.text(), "CAT", { wholeWord: true });
  act(() => target.highlight(matches, 0));
  expect(view.container.querySelector(".markie-find-hit--current")).toHaveTextContent("cat");
  act(() => target.replace(matches, "DOG"));
  expect(target.text()).toBe(value.replace("cat", "DOG"));
  act(() => { if (handle) handle.undo(); else editor!.commands.undo(); });
  expect(target.text()).toBe(value);
});
