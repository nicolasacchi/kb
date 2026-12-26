// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { act } from "react-dom/test-utils";
import { parseUnifiedDiff } from "../../lib/diff";
import type { DiffCommentsApi } from "../../lib/reviewComments";
import SplitHunks from "./SplitHunks";
import UnifiedHunks from "./UnifiedHunks";

vi.mock("../../hooks/useReviewMutationsAdmitted", () => ({
  REVIEW_MUTATIONS_ADMITTED_HINT: "",
  useReviewMutationsAdmitted: () => ({ admitted: true, unknown: false }),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// Line 5 of the old file is line 7 of the new one; then a changed line, 6 and 8.
const DIFF = `diff --git a/a.rs b/a.rs
--- a/a.rs
+++ b/a.rs
@@ -5,2 +7,2 @@
 same
-before
+after
`;

let host: HTMLDivElement;
let root: Root;
const onCreate = vi.fn(async () => {});

function mount(view: typeof UnifiedHunks | typeof SplitHunks) {
  const comments = {
    reviewId: 1,
    byLine: new Map(),
    orphansByPath: new Map(),
    wholeFileByPath: new Map(),
    findingsById: new Map(),
    overlay: "all",
    onCreate,
  } as unknown as DiffCommentsApi;
  root = createRoot(host);
  act(() => root.render(createElement(view, { path: "a.rs", parsed: parseUnifiedDiff(DIFF), comments })));
}

const click = async (selector: string) => {
  await act(async () => host.querySelector<HTMLElement>(selector)!.click());
};
const gutter = (side: "old" | "new", line: number) => click(`button[data-kbc-review-compose-${side}="${line}"]`);
const box = () => host.querySelector<HTMLTextAreaElement>("textarea.kbc-rcompose__body")!;
const type = (text: string) =>
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(box(), text);
    box().dispatchEvent(new Event("input", { bubbles: true }));
  });

beforeEach(() => {
  host = document.body.appendChild(document.createElement("div"));
  onCreate.mockClear();
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  sessionStorage.clear();
});

describe.each([
  ["unified", UnifiedHunks],
  ["split", SplitHunks],
])("a comment being written in the %s diff", (_name, view) => {
  it("follows the other line number of an unchanged line, and is gone once sent", async () => {
    mount(view);
    await gutter("old", 5);
    type("my comment");
    await gutter("new", 7);
    expect(box().value).toBe("my comment");
    await click("[data-kbc-review-composer-submit]");
    expect(onCreate).toHaveBeenCalledWith("new", 7, undefined, "my comment", "note");
    expect(sessionStorage.length).toBe(0);
    await gutter("old", 5);
    expect(box().value).toBe("");
  });

  it("stays with its own line when the line was changed", async () => {
    mount(view);
    await gutter("old", 6);
    type("about the old one");
    await gutter("new", 8);
    expect(box().value).toBe("");
    await gutter("old", 6);
    expect(box().value).toBe("about the old one");
  });
});
