// @vitest-environment jsdom
// The questions of the Now tab against a small board that behaves as the daemon's does: what is posted changes it, and
// the page reads it again.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { useSyncExternalStore, type ReactNode } from "react";
import type { SlateBoardCard, SlatePostBody } from "../../../api/slateTypes";
import type { SlateWriteResult } from "../../../hooks/useSlates";

const net = vi.hoisted(() => ({ post: null as unknown as (slug: string, body: SlatePostBody) => Promise<SlateWriteResult> }));
vi.mock("../../../hooks/useSlates", () => ({ SPA_PROV: { harness: "spa", origin: "human" }, useSlateWrite: () => (slug: string, body: SlatePostBody) => net.post(slug, body) }));

import { clearDrafts } from "../../drafts";
import { Questions, type QuestionsProps } from "./Questions";
import { SID, card, who } from "./boardRows.testkit";

const NOW = 1_700_000_000;
const NONE = new Set<string>();
const LINE = "which page first? going with the short one — ok, or the long one?";
const ask = (seq: number, over: Partial<SlateBoardCard> = {}) => card(seq, "ask", { to: "you", waits_for_you: true, line: LINE, age_secs: 240, who: who({ session_id: SID }), ...over });

/** The questions on the board now, and what was posted to it. */
let waits: SlateBoardCard[];
let posts: [string, SlatePostBody][];
let refuse: SlateWriteResult | null;
let hold: (() => void) | null;
const readers = new Set<() => void>();
const set = (next: SlateBoardCard[]): void => {
  waits = next;
  readers.forEach((r) => r());
};
const say = (next: SlateBoardCard[]): void => act(() => set(next));

function Host(over: Partial<QuestionsProps>): ReactNode {
  const now = useSyncExternalStore((r) => (readers.add(r), () => readers.delete(r)), () => waits);
  return (
    <MemoryRouter>
      <div data-testid="now-rail">
        <textarea data-testid="other-field" />
        <Questions termId="t1" slug="demo" waits={now} readUnix={NOW} nowUnix={NOW} sid={SID} elsewhere={NONE} terms={TERMS} termsOk live={LIVE} {...over} />
      </div>
    </MemoryRouter>
  );
}
const TERMS = [{ id: "t1", harness: "claude", cwd: "/w/demo", pane_dead: false, stale: false, started_unix: 1, session_id: SID }] as unknown as QuestionsProps["terms"];
const LIVE: QuestionsProps["live"] = [];

const id = (t: string) => screen.queryByTestId(t);
const press = async (t: string): Promise<void> => {
  await act(async () => void fireEvent.click(screen.getByTestId(t)));
};
const type = (text: string) => fireEvent.change(screen.getByTestId("now-q-field"), { target: { value: text } });
const line = () => screen.getByTestId("now-q-line").textContent;

beforeEach(() => {
  waits = [ask(5)];
  posts = [];
  refuse = null;
  hold = null;
  let head = 10;
  const before = new Map<number, SlateBoardCard[]>();
  net.post = async (slug, body) => {
    posts.push([slug, body]);
    if (hold) await new Promise<void>((r) => (hold = r));
    if (refuse) return refuse;
    head += 1;
    if (body.kind === "drop") set(before.get(body.re!) ?? waits);
    else {
      before.set(head, waits);
      set(waits.filter((c) => c.seq !== body.re));
    }
    return { ok: true, seq: head };
  };
});
afterEach(() => {
  cleanup();
  clearDrafts();
  readers.clear();
});

describe("a question", () => {
  it("is not there without one: no heading, no words", () => {
    waits = [];
    render(<Host />);
    expect(screen.queryByRole("heading")).toBeNull();
    expect(screen.getByTestId("now-questions").textContent).toBe("");
  });

  it("is as old as the board said, also when the page's clock stands before the reading", () => {
    render(<Host nowUnix={NOW - 29} />);
    expect(line()).toBe("Asked 4 min ago.");
  });

  it("stands in full with its age and the way to what the line does not say", () => {
    waits = [ask(5), ask(6, { body: "the rest", line: "Do we round?" })];
    render(<Host />);
    expect(screen.getByRole("heading").textContent).toBe("Questions for you");
    expect(screen.getAllByTestId("now-q-line").map((e) => e.textContent)).toEqual(["Asked 4 min ago.", "Asked 4 min ago."]);
    // Only the first says what the agent would do; only the second has more to read.
    expect(screen.getAllByTestId("now-q-yes")).toHaveLength(1);
    expect(screen.getAllByTestId("now-q-more").map((a) => a.getAttribute("href"))).toEqual(["/slates/demo?post=6"]);
  });

  it("says who asked, and what another agent answered; it still waits", () => {
    waits = [ask(5, { who: who({ session_id: "s-9" }), answers: 1, last_answer: { seq: 6, line: "the long one", who: who(), age_secs: 1 } })];
    render(<Host live={[{ session_id: "s-9", name: "Prices" }] as unknown as QuestionsProps["live"]} />);
    expect(line()).toBe("From Prices. Asked 4 min ago. An agent answered: the long one");
    expect(id("now-q-yes")).not.toBeNull();
  });

  it("hostile words stay words", () => {
    waits = [ask(5, { line: '<img src=x onerror="alert(1)"> **b**' })];
    const { container } = render(<Host />);
    expect(container.querySelector("img, b, strong")).toBeNull();
    expect(screen.getByTestId("now-q-text").textContent).toContain("**b**");
  });
});

describe("answering", () => {
  it("one press sends the one sentence to the number he saw; the row stays and Undo opens it again", async () => {
    render(<Host />);
    await press("now-q-yes");
    expect(posts).toEqual([["demo", { kind: "answer", line: "Yes, go with what you suggest.", re: 5, prov: { harness: "spa", origin: "human" } }]]);
    expect(screen.getByTestId("now-q-said").textContent).toBe("You answered: Yes, go with what you suggest.");
    expect(line()).toBe("Read at your next message, or sooner.");
    expect(document.activeElement).toBe(id("now-q-undo"));
    await press("now-q-undo");
    expect(posts[1][1]).toMatchObject({ kind: "drop", re: 11 });
    expect(id("now-q-yes")).not.toBeNull();
    expect(line()).toBe("Taken back. The agent may have read it already.");
  });

  it("by hand: Enter sends one line, a line being composed does not", async () => {
    render(<Host />);
    await press("now-q-write");
    expect(document.activeElement).toBe(id("now-q-field"));
    type("the long\none");
    fireEvent.keyDown(screen.getByTestId("now-q-field"), { key: "Enter", isComposing: true });
    expect(posts).toHaveLength(0);
    await act(async () => void fireEvent.keyDown(screen.getByTestId("now-q-field"), { key: "Enter" }));
    expect(posts[0][1]).toMatchObject({ line: "the long one", re: 5 });
    expect(id("now-q-field")).toBeNull();
  });

  it("Escape and Cancel close the field and keep the text; the panel under it does not see the Escape", async () => {
    const seen = vi.fn();
    render(<div onKeyDown={seen}><Host /></div>);
    await press("now-q-write");
    type("half a");
    fireEvent.keyDown(screen.getByTestId("now-q-field"), { key: "Escape" });
    expect(seen).not.toHaveBeenCalled();
    expect(screen.getByTestId("now-q-write").textContent).toBe("Unfinished answer");
    await press("now-q-write");
    expect((screen.getByTestId("now-q-field") as HTMLTextAreaElement).value).toBe("half a");
    await press("now-q-cancel");
    expect(screen.getByTestId("now-q-write").textContent).toBe("Unfinished answer");
    expect(posts).toHaveLength(0);
  });

  it("a refusal stands under the field in plain words, and the text stays", async () => {
    refuse = { ok: false, code: "slate-rate", why: "slate rate" };
    render(<Host />);
    await press("now-q-write");
    type("the long one");
    await press("now-q-send");
    expect(screen.getByTestId("now-q-why").textContent).toBe("Too many posts in one minute. Try again in a moment.");
    expect((screen.getByTestId("now-q-field") as HTMLTextAreaElement).value).toBe("the long one");
    refuse = { ok: false, code: null, why: "" };
    await press("now-q-send");
    expect(screen.getByTestId("now-q-why").textContent).toBe("kb did not answer. Try again.");
    refuse = null;
    await press("now-q-send");
    expect(id("now-q-why")).toBeNull();
    expect(id("now-q-said")).not.toBeNull();
  });

  it("goes to the board and the number it was written for, also when the terminal is switched while it is on its way", async () => {
    hold = () => {};
    const { rerender } = render(<Host key="t1" />);
    await press("now-q-yes");
    rerender(<Host key="t2" termId="t2" slug="other" />);
    await act(async () => hold?.());
    expect(posts.map(([slug, p]) => [slug, p.re])).toEqual([["demo", 5]]);
  });
});

describe("while he writes", () => {
  it("an edited question keeps his text, says that it changed, and the first Send only says that he read it", async () => {
    render(<Host />);
    await press("now-q-write");
    type("the long one");
    say([ask(8, { was: 5, line: "or none at all?" })]);
    expect(screen.getByTestId("now-q-text").textContent).toBe("or none at all?");
    expect((screen.getByTestId("now-q-field") as HTMLTextAreaElement).value).toBe("the long one");
    expect(line()).toBe("The question has changed. Read it again.");
    await press("now-q-send");
    expect(posts).toHaveLength(0);
    expect(line()).toBe("Press again to send your answer.");
    await press("now-q-send");
    expect(posts[0][1]).toMatchObject({ re: 8, line: "the long one" });
  });

  it("one that is closed meanwhile keeps the text and cannot be sent", async () => {
    render(<Host />);
    await press("now-q-write");
    type("the long one");
    say([]);
    expect(line()).toBe("This question is closed.");
    expect((screen.getByTestId("now-q-send") as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByTestId("now-q-field") as HTMLTextAreaElement).value).toBe("the long one");
  });

  it("a new question waits until he leaves the field, any field of the tab", async () => {
    render(<Host />);
    act(() => screen.getByTestId("other-field").focus());
    say([ask(5), ask(6)]);
    expect(screen.getAllByTestId("now-q")).toHaveLength(1);
    await act(async () => {
      screen.getByTestId("other-field").blur();
      await new Promise((r) => setTimeout(r, 5));
    });
    expect(screen.getAllByTestId("now-q").map((e) => e.dataset.seq)).toEqual(["5", "6"]);
  });

  it("one that changed under the held button is not answered", async () => {
    render(<Host />);
    const yes = screen.getByTestId("now-q-yes");
    fireEvent.pointerDown(yes);
    say([ask(8, { was: 5, line: "delete it? default: yes" })]);
    expect(screen.getByTestId("now-q-text").textContent).toBe(LINE);
    await act(async () => void fireEvent.click(yes));
    expect(posts).toHaveLength(0);
    expect(screen.getByTestId("now-q-text").textContent).toBe("delete it? default: yes");
    expect(line()).toBe("The question has changed. Read it again.");
    await press("now-q-yes");
    expect(posts[0][1]).toMatchObject({ re: 8 });
  });

  it("the text comes back with the tab, also to a question that was edited meanwhile", async () => {
    const { unmount } = render(<Host />);
    await press("now-q-write");
    type("the long one");
    unmount();
    waits = [ask(8, { was: 5 })];
    render(<Host />);
    expect((screen.getByTestId("now-q-field") as HTMLTextAreaElement).value).toBe("the long one");
    expect(line()).toBe("The question has changed. Read it again.");
  });
});

describe("the asker is gone", () => {
  const quiet = () => ask(5, { author_ended: true });
  it("silent for hours with its terminal open is not gone", () => {
    waits = [quiet()];
    render(<Host />);
    expect(id("now-q-close")).toBeNull();
    expect(line()).toBe("Asked 4 min ago.");
  });
  it("without a terminal it may have ended, and the question can be closed and opened again", async () => {
    waits = [quiet()];
    render(<Host terms={[]} sid={undefined} />);
    expect(line()).toBe("From another agent, may have ended. Asked 4 min ago.");
    // Too long for one line of the panel: it has two, and keeps them when it says something short.
    const two = () => screen.getByTestId("now-q-line").classList.contains("kb-nowq2__quiet--two");
    expect(two()).toBe(true);
    await press("now-q-close");
    expect(posts[0][1]).toMatchObject({ kind: "done", re: 5, line: "Not needed any more" });
    expect(screen.getByTestId("now-q-said").textContent).toBe("Question closed");
    expect(line()).toBe("Kept on the board.");
    expect(two()).toBe(true);
    await press("now-q-undo");
    expect(line()).toBe("The question is open again.");
    expect(id("now-q-close")).not.toBeNull();
  });
});
