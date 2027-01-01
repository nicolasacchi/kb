// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useSyncExternalStore, type ReactNode } from "react";
import type { SlateBoardCard, SlateBoardResponse, SlatePostBody } from "../../../api/slateTypes";
import type { SlateWriteResult } from "../../../hooks/useSlates";

const net = vi.hoisted(() => ({ post: null as unknown as (slug: string, body: SlatePostBody) => Promise<SlateWriteResult> }));
vi.mock("../../../hooks/useSlates", () => ({ SPA_PROV: { harness: "spa", origin: "human" }, useSlateWrite: () => (slug: string, body: SlatePostBody) => net.post(slug, body) }));

import { clearDrafts } from "../../drafts";
import { Notes } from "./Notes";
import { SID, board, card, who } from "./boardRows.testkit";

const NOW = 1_700_000_000;
const DAY = 86_400;
const you = who({ origin: "human", harness: "spa", tag: "you" });
const note = (seq: number, line = `note ${seq}`, over: Partial<SlateBoardCard> = {}) => card(seq, "warn", { line, who: you, ...over });

let now: SlateBoardResponse | undefined;
let posts: SlatePostBody[];
let refuse: SlateWriteResult | null;
const readers = new Set<() => void>();
const put = (cards: SlateBoardCard[]): void => {
  now = board({ warn: cards });
  readers.forEach((r) => r());
};

function Host(): ReactNode {
  const b = useSyncExternalStore((r) => (readers.add(r), () => readers.delete(r)), () => now);
  return (
    <div data-testid="now-rail">
      <Notes termId="t1" slug="demo" board={b} readUnix={NOW} nowUnix={NOW} />
    </div>
  );
}
const press = async (el: HTMLElement): Promise<void> => {
  await act(async () => void fireEvent.click(el));
};
const lines = () => screen.queryAllByTestId("now-note-line").map((e) => e.textContent);
const texts = () => screen.queryAllByTestId("now-note-text").map((e) => e.textContent);

beforeEach(() => {
  now = undefined;
  posts = [];
  refuse = null;
  let head = 20;
  net.post = async (_slug, body) => {
    posts.push(body);
    if (refuse) return refuse;
    head += 1;
    const cards = now?.sections.warn ?? [];
    put(body.kind === "drop" ? cards.filter((c) => c.seq !== body.re) : [...cards, note(head, body.line, { age_secs: 0, body: body.body ?? null })]);
    return { ok: true, seq: head };
  };
});
afterEach(() => {
  cleanup();
  clearDrafts();
  readers.clear();
});

describe("notes for all agents", () => {
  it("without a note it is one row, without a heading; the first note makes the board", async () => {
    render(<Host />);
    expect(screen.queryByRole("heading")).toBeNull();
    await press(screen.getByTestId("now-note-add"));
    const field = screen.getByTestId("now-note-field") as HTMLTextAreaElement;
    expect(document.activeElement).toBe(field);
    expect(screen.getByTestId("now-notes").textContent).toContain("Agents of demo read it at their next message. It does not stop one that is working.");
    fireEvent.change(field, { target: { value: "Do not touch\nthe shop." } });
    await act(async () => void fireEvent.keyDown(field, { key: "Enter" }));
    expect(posts).toEqual([{ kind: "warn", line: "Do not touch the shop.", prov: { harness: "spa", origin: "human" } }]);
    expect([texts(), lines()]).toEqual([["Do not touch the shop."], ["just now"]]);
    expect(screen.getByRole("heading").textContent).toBe("Notes for all agents");
    expect(document.activeElement).toBe(screen.getByTestId("now-note-add"));
  });

  it("Escape keeps the text; a refusal stands under the field and keeps it too", async () => {
    render(<Host />);
    await press(screen.getByTestId("now-note-add"));
    fireEvent.change(screen.getByTestId("now-note-field"), { target: { value: "half" } });
    fireEvent.keyDown(screen.getByTestId("now-note-field"), { key: "Escape" });
    expect(screen.getByTestId("now-note-add").textContent).toBe("Unfinished note");
    await press(screen.getByTestId("now-note-add"));
    refuse = { ok: false, code: "too-many-open-warns", why: "too many" };
    await press(screen.getByTestId("now-note-save"));
    expect(screen.getByTestId("now-note-why").textContent).toBe("There is no room for another note. Remove one first.");
    expect((screen.getByTestId("now-note-field") as HTMLTextAreaElement).value).toBe("half");
  });

  it("the bin removes at once, the row stays struck through in its place, and Undo posts the same text and body", async () => {
    put([note(3, "one", { body: "why" }), note(5, "two", { age_secs: 9 * DAY })]);
    render(<Host />);
    expect(lines()).toEqual(["9 days ago. Still needed?", "2 min ago"]);
    await press(screen.getByRole("button", { name: "Remove note: one" }));
    expect(posts[0]).toMatchObject({ kind: "drop", re: 3 });
    expect([texts(), lines()[1]]).toEqual([["two", "one"], "Removed"]);
    expect(document.activeElement).toBe(screen.getByTestId("now-note-undo"));
    await press(screen.getByTestId("now-note-undo"));
    expect(posts[1]).toMatchObject({ kind: "warn", line: "one", body: "why" });
    expect([texts(), lines()[1]]).toEqual([["two", "one"], "just now"]);
  });

  it("three of his stand at a time, and then Undo waits too", async () => {
    put([note(1), note(2), note(3)]);
    render(<Host />);
    expect(screen.queryByTestId("now-note-add")).toBeNull();
    expect(screen.getByTestId("now-note-full").textContent).toBe("3 notes. Remove one to add another.");
    await press(screen.getAllByTestId("now-note-remove")[0]);
    expect((screen.getByTestId("now-note-undo") as HTMLButtonElement).disabled).toBe(false);
    act(() => put([note(1), note(2), note(9)]));
    expect((screen.getByTestId("now-note-undo") as HTMLButtonElement).disabled).toBe(true);
  });

  it("one written in a terminal in his name stands last, says so, and takes none of his places", () => {
    put([note(9, "typed", { who: who({ origin: "human", session_id: SID }) }), note(1), note(2), card(4, "warn")]);
    render(<Host />);
    expect(texts()).toEqual(["note 2", "note 1", "typed"]);
    expect(lines()[2]).toBe("2 min ago. Written in a terminal in your name");
    expect(screen.queryByTestId("now-note-add")).not.toBeNull();
  });

  it("hostile words stay words", () => {
    put([note(1, "<img src=x onerror=alert(1)> **b**")]);
    const { container } = render(<Host />);
    expect(container.querySelector("img, strong")).toBeNull();
  });
});
