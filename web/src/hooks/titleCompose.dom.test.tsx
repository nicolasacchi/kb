// @vitest-environment jsdom
// TITLEHUB - the "(n) " attention prefix and a page's own title compose in every
// order, because every write goes through the one module (useDocumentTitle).
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { resetAttentionForTest, setAttentionCount, setExtraAttention, useDocumentTitle } from "./useDocumentTitle";

function Hub() {
  useDocumentTitle("Terminals");
  return null;
}
function Term({ title }: { title: string | null }) {
  useDocumentTitle(title, { bare: true });
  return null;
}

const TERM = "claude · alpha — terminal";

beforeEach(() => {
  resetAttentionForTest();
  document.title = "kb";
});
afterEach(() => {
  cleanup();
  resetAttentionForTest();
  document.title = "kb";
});

describe("title composition", () => {
  it("count set BEFORE the page mounts: the page title carries the prefix", () => {
    act(() => setAttentionCount(2));
    render(<Hub />);
    expect(document.title).toBe("(2) Terminals · kb");
  });

  it("page first, count after: prefixed, base kept; count falling keeps the base until it clears", () => {
    render(<Term title={TERM} />);
    expect(document.title).toBe(TERM);
    act(() => setAttentionCount(2));
    expect(document.title).toBe(`(2) ${TERM}`);
    act(() => setAttentionCount(1));
    expect(document.title).toBe(`(1) ${TERM}`);
    act(() => setAttentionCount(0));
    expect(document.title).toBe(TERM);
  });

  it("a bare title is not suffixed; null falls back to kb", () => {
    const { rerender } = render(<Term title={null} />);
    expect(document.title).toBe("kb");
    rerender(<Term title={TERM} />);
    expect(document.title).toBe(TERM);
  });

  it("unmount restores the BASE with the CURRENT count, never a captured string", () => {
    act(() => setAttentionCount(2));
    const { unmount } = render(<Term title={TERM} />);
    expect(document.title).toBe(`(2) ${TERM}`);
    act(() => setAttentionCount(1));
    unmount();
    expect(document.title).toBe("(1) kb");
  });

  it("hub -> terminal -> hub keeps the count", () => {
    act(() => setAttentionCount(1));
    const hub = render(<Hub />);
    expect(document.title).toBe("(1) Terminals · kb");
    hub.unmount();
    const t = render(<Term title={TERM} />);
    expect(document.title).toBe(`(1) ${TERM}`);
    t.unmount();
    render(<Hub />);
    expect(document.title).toBe("(1) Terminals · kb");
  });

  it("finished-unseen (extra) composes with the blocked count over the page base", () => {
    render(<Term title={TERM} />);
    act(() => setAttentionCount(1));
    act(() => setExtraAttention(2));
    expect(document.title).toBe(`(3) ${TERM}`);
    act(() => setExtraAttention(0));
    expect(document.title).toBe(`(1) ${TERM}`);
  });
});
