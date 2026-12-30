// @vitest-environment jsdom
//
// The slate history: each row says in words why it is gone, and loading, empty
// and error read the same on a computer and on a phone.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import HistoryDrawer from "./HistoryDrawer";
import type { SlateHistoryRow } from "../../api/slateTypes";

const row = (seq: number, reason: SlateHistoryRow["reason"], why?: string): SlateHistoryRow => ({
  post: { seq, kind: "take", line: `line ${seq}` } as SlateHistoryRow["post"],
  hidden_by: seq + 10,
  reason,
  who: "codex/8f2a",
  why,
  at: 1,
});

afterEach(cleanup);

const mount = (props: Partial<Parameters<typeof HistoryDrawer>[0]>) => {
  const onRetry = vi.fn();
  render(
    <HistoryDrawer open rows={[]} loading={false} error={null} onRetry={onRetry} onClose={() => {}} {...props} />,
  );
  return { onRetry };
};

describe("the slate history", () => {
  it("says the reason, who and what replaced it on each row", () => {
    mount({ rows: [row(1, "dropped", "out of date"), row(2, "superseded")] });
    const at = (seq: number) => document.querySelector(`[data-hist-seq="${seq}"]`)!;
    expect(at(1).textContent).toContain("dropped in #11 · out of date · codex/8f2a");
    expect(at(2).textContent).toContain("superseded by #12");
    expect(at(1).querySelector("s")!.textContent).toBe("line 1");
    expect(at(1).classList.contains("kb-panel__row")).toBe(true);
  });

  it("flashes the asked row", () => {
    Element.prototype.scrollIntoView = vi.fn();
    mount({ rows: [row(1, "dropped"), row(2, "superseded")], flashSeq: 2 });
    expect(document.querySelector('[data-hist-seq="2"]')!.classList.contains("is-flashing")).toBe(true);
    expect(document.querySelector('[data-hist-seq="1"]')!.classList.contains("is-flashing")).toBe(false);
  });

  it.each([false, true])("reads the same loading, empty and failed (phone: %s)", (mobile) => {
    mount({ mobile, loading: true });
    expect(screen.getByText("Loading history…")).toBeTruthy();
    cleanup();
    mount({ mobile });
    expect(screen.getByText("Nothing has been removed or rewritten yet.")).toBeTruthy();
    cleanup();
    const { onRetry } = mount({ mobile, error: "boom" });
    expect(screen.getByText("History could not be loaded.")).toBeTruthy();
    expect(screen.queryByText("Nothing has been removed or rewritten yet.")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(onRetry).toHaveBeenCalled();
  });
});
