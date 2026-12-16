import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { Match } from "@/lib/doc-search";
import type { FindTarget } from "@/lib/find-target";
import { FindBar } from "./find-bar";

type SpiedTarget = FindTarget & {
  text: ReturnType<typeof vi.fn>;
  highlight: ReturnType<typeof vi.fn>;
  reveal: ReturnType<typeof vi.fn>;
  replace: ReturnType<typeof vi.fn>;
  release: ReturnType<typeof vi.fn>;
};

function makeTarget(text: string, caret = 0) {
  const state = { text };
  const target = {
    text: vi.fn(() => state.text),
    caret: () => caret,
    highlight: vi.fn(),
    reveal: vi.fn(),
    replace: vi.fn(),
    release: vi.fn(),
  } as unknown as SpiedTarget;
  return { target, state };
}

function renderBar(
  overrides: Partial<React.ComponentProps<typeof FindBar>> = {},
  text = "one two Two two three"
) {
  const { target, state } = makeTarget(text);
  const onClose = vi.fn();
  const props = {
    open: true,
    withReplace: false,
    target,
    canReplace: true,
    revision: "r0",
    onClose,
    ...overrides,
  };
  const view = render(<FindBar {...props} />);
  return { ...view, target, state, onClose, props };
}

// The bar searches a beat after the last keystroke, so anything asserting on
// the match set waits for that search to land instead of reading the field.
const settled = (label: string) => screen.findByText(label);

describe("FindBar", () => {
  it("renders nothing while closed", () => {
    const { container } = renderBar({ open: false });
    expect(container).toBeEmptyDOMElement();
  });

  it("is a labelled search landmark with a focused query field", () => {
    renderBar();
    expect(screen.getByRole("search", { name: "Find in document" })).toBeInTheDocument();
    expect(screen.getByLabelText("Find")).toHaveFocus();
  });

  it("counts matches and highlights them as the user types", async () => {
    const user = userEvent.setup();
    const { target } = renderBar();

    await user.keyboard("two");
    expect(await settled("1 of 3")).toBeInTheDocument();

    // "1 of 3" is drawn by the render that picks the current match, and the
    // pane hears about it in that render's effect, which React can run a task
    // later. Until then the last highlight is the one before a match was
    // picked, so wait for the pane to be told rather than reading it at once.
    await waitFor(() => expect(target.highlight.mock.lastCall?.[1]).toBe(0));
    const [matches] = target.highlight.mock.lastCall as [Match[], number];
    expect(matches).toHaveLength(3);
    expect(target.reveal).toHaveBeenCalled();
  });

  it("reports no results and disables stepping for a query that misses", async () => {
    const user = userEvent.setup();
    renderBar();
    await user.keyboard("zebra");
    expect(await settled("No results")).toBeInTheDocument();
    expect(screen.getByTitle("Next match (⏎)")).toBeDisabled();
    expect(screen.getByTitle("Previous match (⇧⏎)")).toBeDisabled();
  });

  it("steps forward and wraps with Enter", async () => {
    const user = userEvent.setup();
    renderBar();
    await user.keyboard("two");
    expect(await settled("1 of 3")).toBeInTheDocument();
    await user.keyboard("{Enter}");
    expect(screen.getByText("2 of 3")).toBeInTheDocument();
    await user.keyboard("{Enter}{Enter}");
    expect(screen.getByText("1 of 3")).toBeInTheDocument();
  });

  it("steps backward with Shift+Enter", async () => {
    const user = userEvent.setup();
    renderBar();
    await user.keyboard("two");
    await settled("1 of 3");
    await user.keyboard("{Shift>}{Enter}{/Shift}");
    expect(screen.getByText("3 of 3")).toBeInTheDocument();
  });

  it("narrows the match set when Match case is on", async () => {
    const user = userEvent.setup();
    renderBar();
    await user.keyboard("two");
    expect(await settled("1 of 3")).toBeInTheDocument();

    const aa = screen.getByRole("button", { name: "Match case" });
    expect(aa).toHaveAttribute("aria-pressed", "false");
    await user.click(aa);
    expect(aa).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByText("1 of 2")).toBeInTheDocument();
  });

  it("narrows the match set when Whole word is on", async () => {
    const user = userEvent.setup();
    renderBar({}, "on one only on");
    await user.keyboard("on");
    expect(await settled("1 of 4")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Whole word" }));
    expect(screen.getByText("1 of 2")).toBeInTheDocument();
  });

  it("hides the replace row until it is asked for", async () => {
    const user = userEvent.setup();
    renderBar();
    expect(screen.queryByLabelText("Replace with")).toBeNull();

    const toggle = screen.getByRole("button", { name: "Show replace" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    await user.click(toggle);
    expect(screen.getByLabelText("Replace with")).toBeInTheDocument();
  });

  it("opens straight into replace mode when asked", () => {
    renderBar({ withReplace: true });
    expect(screen.getByLabelText("Replace with")).toBeInTheDocument();
  });

  it("replaces only the current match", async () => {
    const user = userEvent.setup();
    const { target } = renderBar({ withReplace: true });
    await user.click(screen.getByLabelText("Find"));
    await user.keyboard("two");
    await settled("1 of 3");
    await user.click(screen.getByLabelText("Replace with"));
    await user.keyboard("2");

    await user.click(screen.getByTitle("Replace this match"));
    const [matches, replacement] = target.replace.mock.lastCall as [Match[], string];
    expect(matches).toHaveLength(1);
    expect(replacement).toBe("2");
  });

  it("replaces every match at once", async () => {
    const user = userEvent.setup();
    const { target } = renderBar({ withReplace: true });
    await user.click(screen.getByLabelText("Find"));
    await user.keyboard("two");
    await settled("1 of 3");
    await user.click(screen.getByTitle("Replace every match"));
    const [matches] = target.replace.mock.lastCall as [Match[], string];
    expect(matches).toHaveLength(3);
  });

  it("will not replace while the field is ahead of the match set", async () => {
    const user = userEvent.setup();
    const { target } = renderBar({ withReplace: true });
    await user.click(screen.getByLabelText("Find"));
    await user.keyboard("tw");
    await settled("1 of 3");
    // The field now says "two"; for a beat the matches are still "tw"'s.
    await user.keyboard("o");
    const all = screen.getByTitle("Replace every match");
    expect(all).toBeDisabled();
    fireEvent.click(all);
    expect(target.replace).not.toHaveBeenCalled();
    await waitFor(() => expect(all).toBeEnabled());
    await user.click(all);
    const [matches] = target.replace.mock.lastCall as [Match[], string];
    expect(matches).toHaveLength(3);
  });

  it("settles the query before stepping, so Enter never walks the previous query's matches", async () => {
    const user = userEvent.setup();
    const { target } = renderBar();
    await user.keyboard("tw");
    await settled("1 of 3");
    // The count lands a render before the reveal effect; wait for "tw"'s own
    // reveal so it is not counted among what Enter revealed.
    await waitFor(() => expect(target.reveal).toHaveBeenLastCalledWith({ from: 4, to: 6 }));
    const revealsBefore = target.reveal.mock.calls.length;
    // The field says "two"; for a beat the matches are still "tw"'s. Enter in
    // that beat lands on what the field says, never on the second "tw".
    await user.keyboard("o{Enter}");
    await waitFor(() => expect(target.reveal.mock.calls.length).toBeGreaterThan(revealsBefore));
    // Past the debounce too, so a late settle cannot step either.
    await new Promise((resolve) => setTimeout(resolve, 150));
    const revealed = target.reveal.mock.calls.slice(revealsBefore).map(([m]) => m as Match);
    for (const m of revealed) expect(m.to - m.from).toBe("two".length);
    expect(revealed).not.toContainEqual({ from: 8, to: 10 });
    expect(screen.getByText("1 of 3")).toBeInTheDocument();
    // A second Enter steps through what the field says.
    await user.keyboard("{Enter}");
    expect(screen.getByText("2 of 3")).toBeInTheDocument();
    expect(target.reveal).toHaveBeenLastCalledWith({ from: 8, to: 11 });
  });

  it("settles the query from the arrows too", async () => {
    const user = userEvent.setup();
    const { target } = renderBar();
    await user.keyboard("tw");
    await settled("1 of 3");
    await user.keyboard("o");
    fireEvent.click(screen.getByTitle("Next match (⏎)"));
    await waitFor(() => expect(target.reveal).toHaveBeenLastCalledWith({ from: 4, to: 7 }));
    expect(screen.getByText("1 of 3")).toBeInTheDocument();
    fireEvent.click(screen.getByTitle("Next match (⏎)"));
    expect(screen.getByText("2 of 3")).toBeInTheDocument();
  });

  it("settles the query from the shortcut too", async () => {
    const user = userEvent.setup();
    const { target } = renderBar();
    await user.keyboard("tw");
    await settled("1 of 3");
    await user.keyboard("o");
    fireEvent.keyDown(window, { code: "KeyG", metaKey: true });
    await waitFor(() => expect(target.reveal).toHaveBeenLastCalledWith({ from: 4, to: 7 }));
    expect(screen.getByText("1 of 3")).toBeInTheDocument();
    fireEvent.keyDown(window, { code: "KeyG", metaKey: true });
    expect(screen.getByText("2 of 3")).toBeInTheDocument();
  });

  it("says why instead of showing dead buttons on a read-only share", async () => {
    const user = userEvent.setup();
    const { target } = renderBar({ withReplace: true, canReplace: false });
    await user.click(screen.getByLabelText("Find"));
    await user.keyboard("two");

    expect(screen.getByText("View only")).toBeInTheDocument();
    expect(screen.queryByTitle("Replace this match")).toBeNull();
    expect(screen.queryByTitle("Replace every match")).toBeNull();
    expect(target.replace).not.toHaveBeenCalled();
  });

  it("hands the caret back to the pane on Escape", async () => {
    const user = userEvent.setup();
    const { target, onClose } = renderBar();
    await user.keyboard("two");
    await settled("1 of 3");
    await user.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(target.release).toHaveBeenCalledTimes(1);
    expect(target.release.mock.lastCall?.[0]).toMatchObject({ from: expect.any(Number) });
  });

  it("closes from the ✕ button too", async () => {
    const user = userEvent.setup();
    const { onClose } = renderBar();
    await user.click(screen.getByTitle("Close (Esc)"));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("steps with ⌘G from anywhere in the window", async () => {
    const user = userEvent.setup();
    renderBar();
    await user.keyboard("two");
    expect(await settled("1 of 3")).toBeInTheDocument();

    window.dispatchEvent(
      new KeyboardEvent("keydown", { code: "KeyG", metaKey: true, bubbles: true })
    );
    expect(await screen.findByText("2 of 3")).toBeInTheDocument();
  });

  it("stops listening for ⌘G once it closes", async () => {
    const user = userEvent.setup();
    const { rerender, props } = renderBar();
    await user.keyboard("two");
    rerender(<FindBar {...props} open={false} />);
    window.dispatchEvent(new KeyboardEvent("keydown", { code: "KeyG", metaKey: true }));
    // nothing rendered, and nothing threw
    expect(screen.queryByRole("search")).toBeNull();
  });

  it("recomputes the match set when the document changes underneath it", async () => {
    const user = userEvent.setup();
    const { rerender, props, state } = renderBar();
    await user.keyboard("two");
    expect(await settled("1 of 3")).toBeInTheDocument();

    state.text = "two";
    rerender(<FindBar {...props} revision="r1" />);
    expect(await settled("1 of 1")).toBeInTheDocument();
  });

  it("does nothing at all with no pane mounted", async () => {
    const user = userEvent.setup();
    renderBar({ target: null });
    await user.keyboard("two");
    expect(await settled("No results")).toBeInTheDocument();
  });

  it("runs one search for a burst of typing, not one per letter", async () => {
    // Every search reads the whole pane and scans it. On a long document, one
    // of those per keystroke is what made the field stutter.
    const user = userEvent.setup();
    const { target } = renderBar();
    await user.keyboard("two");
    expect(await settled("1 of 3")).toBeInTheDocument();
    expect(target.text).toHaveBeenCalledTimes(1);
  });
});
