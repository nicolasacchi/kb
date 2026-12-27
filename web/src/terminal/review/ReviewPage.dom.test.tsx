// @vitest-environment jsdom
//
// The To review page through its real route, cards, composer, conversation hooks and marks. The terminals list and
// the live rows are given; the daemon behind the text and the messages is a stub. Everything it says is invented.
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import type { Item } from "../../api/generated/Item";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { Turn } from "../../api/generated/Turn";
import type { TermRow } from "../../api/terms";

const m = vi.hoisted(() => ({
  admitted: true,
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
  live: { rows: [] as unknown[], loading: false, error: false },
}));
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  useIdentity: () => ({ terminal_admitted: m.admitted }) as never,
}));
vi.mock("../../components/ConfirmProvider", () => ({ useConfirm: () => async () => true, useConfirmOptional: () => async () => true }));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../../hooks/useLiveSessions", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useLiveSessions")>()),
  useLiveSessions: () => m.live,
}));
const NOW = 1_000_000_000;
vi.mock("../../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));

import TerminalsReviewRoute from "../../routes/terminalsReview";
import { resetConvTailBackoff } from "../../hooks/useConvTail";
import { resetAttentionForTest, setExtraAttention } from "../../hooks/useDocumentTitle";
import { __resetToasts, peekToasts } from "../../lib/toast";
import { makeServer, mkTurn, stubView } from "../convview/convTurnsFixture.testutil";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { __resetLooked, readMark, writeMark } from "../looked";
import { __resetMarks, peekMarks, setMarks } from "../notify/attention";
import { mkRow } from "../rail/convServer.testkit";
import { FOLD_FROM_PX } from "./ReviewAnswer";
import { AT_ONCE } from "./ReviewPage";
import { REVIEW_PATH } from "./reviewModel";
import { SeenMarks } from "./SeenMarks";

const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const edit = (path: string): Item =>
  ({
    item: "ToolCall",
    name: "Edit",
    kind: "file",
    headline: path,
    input_view: { kind: "Small", pretty: "" },
    result: { preview: "ok", is_error: false, raw: "" },
    unpaired: false,
    path_for_link: path,
  }) as Item;
const says = (text: string): Item => ({ item: "Prose", text });
const talk = (id: string): Turn[] => [
  mkTurn(0, { items: [says(`prompt for ${id}\nsecond line`)] }),
  mkTurn(1, { role: "assistant", items: [says("on it"), edit("/w/src/one.ts"), edit("/w/src/two.ts"), says(`**answer** of ${id}`)] }),
];

type View = (url: string | URL | Request) => Promise<unknown>;
const wire = {
  views: new Map<string, View>(),
  /** The sessions whose text was read, one entry per read. */
  reads: [] as string[],
  tails: [] as string[],
  tail: null as Record<string, unknown> | null,
  posts: [] as Array<{ path: string; body: unknown }>,
  /** The daemon's answer to the next message. */
  reply: null as (() => Response) | null,
  /** Holds every read of a conversation back. */
  gate: Promise.resolve() as Promise<void>,
};

/** A terminal whose agent finished its turn `ago` seconds ago; `looked`: how long ago the operator looked. */
function finished(id: string, ago: number, looked: number | null, live: Partial<LiveStatusRow> = {}): void {
  m.terms = { ...m.terms, terms: [...m.terms.terms, mkTerm(id, { label: id.toUpperCase() })] };
  m.live = { ...m.live, rows: [...m.live.rows, mkLive(`s-${id}`, { state: "waiting", holder: "human", since_unix: NOW - ago, ...live })] };
  if (looked !== null) writeMark(`s-${id}`, { at: (NOW - looked) * 1000, turn: null });
  hold(id, talk(id), NOW - ago - 1);
}
function hold(id: string, turns: Turn[], capturedAt: number): void {
  wire.views.set(`s-${id}`, stubView(makeServer(turns, `${capturedAt}-${turns.length}`)) as unknown as View);
}
/** The live row of terminal `id` changes. */
function now(id: string, live: Partial<LiveStatusRow>, term: Partial<TermRow> = {}): void {
  m.live = { ...m.live, rows: (m.live.rows as LiveStatusRow[]).map((r) => (r.session_id === `s-${id}` ? { ...r, ...live } : r)) };
  m.terms = { ...m.terms, terms: (m.terms.terms as TermRow[]).map((t) => (t.id === id ? { ...t, ...term } : t)) };
}

let bump: () => void = () => undefined;
function Where() {
  const l = useLocation();
  return <output data-testid="where">{l.pathname + l.search}</output>;
}
function Root({ qc }: { qc: QueryClient }) {
  const [, again] = useState(0);
  bump = () => act(() => again((n) => n + 1));
  return (
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[REVIEW_PATH]}>
        <Routes>
          <Route path={REVIEW_PATH} element={<TerminalsReviewRoute />} />
          <Route path="/terminals/:id" element={null} />
          <Route path="/terminals" element={null} />
        </Routes>
        <Where />
        <SeenMarks />
      </MemoryRouter>
    </QueryClientProvider>
  );
}
function open(): void {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
      const { pathname } = new URL(String(input), "http://kb.test");
      if (init?.method === "POST") {
        wire.posts.push({ path: pathname, body: typeof init.body === "string" ? JSON.parse(init.body) : null });
        const reply = wire.reply;
        wire.reply = null;
        return reply?.() ?? json({ entered: true });
      }
      const view = /^\/api\/sessions\/([^/]+)\/view$/.exec(pathname);
      if (view) {
        wire.reads.push(view[1]);
        await wire.gate;
        return wire.views.get(view[1])!(input);
      }
      if (pathname.endsWith("/conversation/tail")) {
        wire.tails.push(pathname.split("/")[3]);
        return json(wire.tail ?? { schema: "kb-conv-tail/1", available: false, reason: "tail-unavailable" });
      }
      return json({}, 404);
    }),
  );
  render(<Root qc={new QueryClient({ defaultOptions: { queries: { retry: false } } })} />);
}

const cards = (): HTMLElement[] => screen.queryAllByTestId("review-card");
const ids = (): Array<string | undefined> => cards().map((c) => c.dataset.term);
const card = (id: string): HTMLElement => cards().find((c) => c.dataset.term === id)!;
const field = (id: string): HTMLTextAreaElement => within(card(id)).getByTestId("kb-drive-input") as HTMLTextAreaElement;
const text = (id: string): string | null => within(card(id)).queryByTestId("review-text")?.textContent ?? null;
const undo = (): void => act(() => peekToasts()[peekToasts().length - 1].action!.onClick());
const lookOf = (id: string): number | undefined => readMark(`s-${id}`)?.at;
function reply(id: string, message: string): void {
  act(() => field(id).focus());
  fireEvent.change(field(id), { target: { value: message } });
  fireEvent.keyDown(field(id), { key: "Enter" });
}

beforeEach(() => {
  localStorage.clear();
  __resetLooked();
  __resetMarks();
  __resetToasts();
  resetAttentionForTest();
  resetConvTailBackoff();
  m.admitted = true;
  m.terms = { terms: [], isLoading: false, isError: false };
  m.live = { rows: [], loading: false, error: false };
  Object.assign(wire, { views: new Map(), reads: [], tails: [], tail: null, posts: [], reply: null, gate: Promise.resolve() });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("which terminals", () => {
  it("the ones that finished since the last look, the oldest end first; what asks is one line that leads to it", () => {
    finished("late", 100, 500);
    finished("early", 300, 500);
    finished("seen", 200, 150);
    finished("never", 250, null);
    finished("marked", 200, null);
    finished("busy", 100, 500, { state: "working", holder: "agent" });
    finished("asks", 100, 500, { blocked: true, state: "working", holder: "agent" });
    // Nobody looked at this one here, but this page saw it finish: the hub marks it.
    setMarks({ marked: { asks: false, finishedUnseen: true } });
    open();
    expect(ids()).toEqual(["early", "marked", "late"]);
    expect(within(card("early")).getByTestId("review-facts").textContent).toContain("finished 5m ago");
    expect(screen.getByRole("article", { name: "EARLY" })).toBe(card("early"));
    const asks = screen.getByTestId("review-asks");
    expect(asks.textContent).toBe("1 terminal asks you something");
    expect(asks.getAttribute("href")).toBe("/terminals?needs=1");
  });

  it("nobody but a caller the terminal tier admits sees the page", () => {
    m.admitted = false;
    finished("a", 100, 500);
    open();
    expect(screen.queryByTestId("review-page")).toBeNull();
    expect(screen.getByText("Terminals are not enabled")).toBeTruthy();
  });

  it("with nothing to review it says so, and lists what still works, the longest first", () => {
    finished("seen", 200, 150);
    finished("new", 100, 500, { state: "working", holder: "agent" });
    finished("old", 900, 500, { state: "working", holder: "agent" });
    finished("never", 250, null);
    open();
    expect(cards()).toEqual([]);
    expect(screen.getByTestId("review-empty").textContent).toContain("Nothing to review.");
    const working = Array.from(screen.getByTestId("review-working").querySelectorAll("li"), (li) => li.dataset.term);
    expect(working).toEqual(["old", "new"]);
    expect(screen.getByTestId("review-working").textContent).toContain("15m");
    expect(screen.getByTestId("review-unknown").textContent).toContain("1 finished terminal was never opened from a browser");
  });

  it("a failed read of the live rows is not an empty page", () => {
    finished("a", 100, 500);
    m.live = { rows: [], loading: false, error: true };
    open();
    expect(screen.getByTestId("review-error")).toBeTruthy();
    expect(screen.queryByTestId("review-empty")).toBeNull();
  });
});

describe("what a card says", () => {
  it("what its agent told stands on top until the terminal was looked at; it puts nobody on the page", () => {
    const told = (ago: number) => ({ told: { text: "It is <b>live</b>", at_unix: NOW - ago } });
    finished("a", 100, 500, told(120));
    finished("old", 100, 500, told(600));
    finished("busy", 100, 500, { state: "working", holder: "agent", ...told(120) });
    open();
    expect(ids()).toEqual(["a", "old"]);
    const line = within(card("a")).getByTestId("told");
    expect(line.textContent).toBe("Told you 2m ago: It is <b>live</b>");
    expect(line.querySelector("b")).toBeNull();
    expect(line.previousElementSibling?.textContent).toBe("A");
    expect(within(card("old")).queryByTestId("told")).toBeNull();
  });

  it("the last prompt in one line, the last answer as Markdown, the files, and no word about where it is from", async () => {
    finished("a", 100, 500);
    open();
    await waitFor(() => expect(text("a")).toBe("answer of a"));
    expect(card("a").querySelector("strong")?.textContent).toBe("answer");
    expect(within(card("a")).getByTestId("review-prompt").textContent).toBe("You: prompt for a second line");
    expect(within(card("a")).getByTestId("review-files").textContent).toContain("2 files changed: one.ts, two.ts");
    expect(within(card("a")).getByTestId("review-changes").getAttribute("href")).toBe("/sessions/s-a");
    expect(within(card("a")).queryByTestId("review-source")).toBeNull();
    // The capture holds the end of the turn: the terminal is not asked.
    expect(wire.tails).toEqual([]);
  });

  it("reads a text only when its card comes near, and a few at a time", async () => {
    const seen: Array<{ el: Element; cb: IntersectionObserverCallback }> = [];
    vi.stubGlobal(
      "IntersectionObserver",
      class {
        constructor(readonly cb: IntersectionObserverCallback) {}
        observe(el: Element): void {
          seen.push({ el, cb: this.cb });
        }
        unobserve(): void {}
        disconnect(): void {}
        takeRecords(): IntersectionObserverEntry[] {
          return [];
        }
      },
    );
    const near = (id: string): void => {
      const at = seen.find((s) => card(id).contains(s.el))!;
      act(() => at.cb([{ isIntersecting: true } as IntersectionObserverEntry], {} as IntersectionObserver));
    };
    const all = ["a", "b", "c", "d", "e"];
    all.forEach((id, i) => finished(id, 500 - i, 900));
    let answer = (): void => undefined;
    wire.gate = new Promise((r) => (answer = r));
    open();
    await act(async () => undefined);
    expect(wire.reads).toEqual([]);
    near("d");
    await waitFor(() => expect(wire.reads).toEqual(["s-d"]));
    for (const id of ["a", "b", "c", "e"]) near(id);
    // The one that is on its way counts.
    await waitFor(() => expect(wire.reads).toEqual(["s-d", "s-a", "s-b"]));
    expect(wire.reads).toHaveLength(AT_ONCE);
    answer();
    await waitFor(() => expect(all.map(text)).toEqual(all.map((id) => `answer of ${id}`)));
    // A card that has its text is not read again, whatever else happens on the page.
    const before = wire.reads.length;
    bump();
    await act(async () => undefined);
    expect(wire.reads).toHaveLength(before);
  });

  it("after a long run the prompt is found further up, and the files are those of the whole run", async () => {
    finished("a", 100, 500);
    const steps = Array.from({ length: 20 }, (_, i) => mkTurn(i + 1, { role: "assistant", items: i === 0 ? [edit("/w/far.ts")] : [says(`step ${i + 1}`)] }));
    hold("a", [mkTurn(0, { items: [says("the far prompt")] }), ...steps], NOW - 101);
    const turns = wire.views.get("s-a")!;
    wire.views.set("s-a", async (url) => {
      if (new URL(String(url), "http://kb.test").searchParams.get("fields") !== "conversation") return turns(url);
      const rows = [mkRow(0, 0, { prompt: "the far prompt" })];
      return json({ kb: "demo", conversation: { schema: "conversation/1", total: 1, from: 0, next_cursor: null, capture_gen: `${NOW - 101}-21`, unchanged: false, rows } });
    });
    open();
    await waitFor(() => expect(text("a")).toBe("step 20"));
    await waitFor(() => expect(within(card("a")).getByTestId("review-prompt").textContent).toBe("You: the far prompt"));
    await waitFor(() => expect(within(card("a")).getByTestId("review-files").textContent).toMatch(/^1 file changed: far\.ts/));
  });

  it("an older capture is filled up from the terminal, with one read, and says so", async () => {
    finished("a", 100, 500);
    hold("a", talk("a"), NOW - 900);
    wire.tail = {
      schema: "kb-conv-tail/1",
      available: true,
      session_id: "s-a",
      turns: [
        { ...mkTurn(2, { items: [says("and now?")] }), provisional: false, stable: true },
        { ...mkTurn(3, { role: "assistant", items: [says("the newest answer")] }), provisional: false, stable: true },
      ],
      capture_newest_turn_id: mkTurn(1).id,
      next_from: 0,
      size: 1,
      gap: false,
      as_of_unix: NOW,
    };
    open();
    await waitFor(() => expect(text("a")).toBe("the newest answer"));
    expect(within(card("a")).getByTestId("review-prompt").textContent).toBe("You: and now?");
    expect(within(card("a")).getByTestId("review-source").textContent).toBe("Read from the terminal. This turn is not captured yet.");
    bump();
    await act(async () => undefined);
    expect(wire.tails).toEqual(["a"]);
  });

  it("an older capture alone is shown as what it is", async () => {
    finished("a", 100, 500);
    hold("a", talk("a"), NOW - 900);
    open();
    await waitFor(() => expect(text("a")).toBe("answer of a"));
    expect(within(card("a")).getByTestId("review-source").textContent).toContain("This is the last capture from 15m ago. It is older than the end of the turn");
  });

  it("a text that cannot be read says so and can be tried again; the card can be answered meanwhile", async () => {
    finished("a", 100, 500);
    const good = wire.views.get("s-a")!;
    wire.views.set("s-a", async () => json({}, 500));
    open();
    const again = await within(card("a")).findByTestId("review-retry");
    wire.views.set("s-a", good);
    fireEvent.click(again);
    await waitFor(() => expect(text("a")).toBe("answer of a"));
    expect(field("a")).toBeTruthy();
  });

  it("what the turn left to see stands between the answer and the reply; without it there is no such row", async () => {
    finished("a", 300, 500);
    finished("b", 100, 500);
    // The terminal's folder is /work/a. Its runner cannot list, so the agent's own write is all that is known.
    hold("a", [mkTurn(0, { items: [says("write it down")] }), mkTurn(1, { role: "assistant", items: [edit("/work/a/plan.md"), says("done")] })], NOW - 301);
    open();
    const row = await within(card("a")).findByRole("group", { name: "To see from A" });
    expect(within(row).getByRole("button", { name: "Open document plan.md" })).toBeTruthy();
    const after = Node.DOCUMENT_POSITION_FOLLOWING;
    expect(within(card("a")).getByTestId("review-text").compareDocumentPosition(row) & after).toBe(after);
    expect(row.compareDocumentPosition(field("a")) & after).toBe(after);
    await waitFor(() => expect(text("b")).toBe("answer of b"));
    expect(within(card("b")).queryByTestId("review-tosee")).toBeNull();
  });

  it("a long answer is folded, and Show all opens it", async () => {
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(FOLD_FROM_PX + 1);
    finished("a", 100, 500);
    open();
    const all = await within(card("a")).findByTestId("review-all");
    const fold = within(card("a")).getByTestId("review-text");
    expect(fold.dataset.folded).toBe("");
    fireEvent.click(all);
    expect(fold.dataset.folded).toBeUndefined();
    expect(all.getAttribute("aria-expanded")).toBe("true");
  });
});

describe("a reply", () => {
  it("goes to its terminal once; the card is seen and leaves, and the keyboard is in the next one's field", async () => {
    finished("a", 300, 500);
    finished("b", 200, 500);
    finished("c", 100, 500);
    open();
    reply("b", "go on");
    // Enter again before the answer: still one message.
    fireEvent.keyDown(field("b"), { key: "Enter" });
    await waitFor(() => expect(ids()).toEqual(["a", "c"]));
    expect(wire.posts).toEqual([{ path: "/api/terms/b/paste", body: { text: "go on", enter: true } }]);
    expect(document.activeElement).toBe(field("c"));
    expect(lookOf("b")).toBeGreaterThan(NOW * 1000);
    // It was sent: it is no draft that waits for the next visit.
    expect(Object.keys(localStorage).filter((k) => k.startsWith("kb.term.draft."))).toEqual([]);

    reply("c", "you too");
    await waitFor(() => expect(ids()).toEqual(["a"]));
    expect(document.activeElement).toBe(field("a"));
    reply("a", "and you");
    await waitFor(() => expect(screen.getByTestId("review-empty")).toBeTruthy());
    expect(document.activeElement).toBe(screen.getByRole("heading", { name: "To review" }));
  });

  it("that was refused stays with its text and the reason, and nothing is marked", async () => {
    finished("a", 300, 500);
    finished("b", 200, 500);
    wire.reply = () => json({ type: "urn:kb:errors:terminal-conflict", detail: "somebody else types there" }, 409);
    open();
    reply("a", "go on");
    await waitFor(() => expect(within(card("a")).getByTestId("kb-drive-caption").textContent).toBe("somebody else types there"));
    expect(field("a").value).toBe("go on");
    expect(document.activeElement).toBe(field("a"));
    expect(lookOf("a")).toBe((NOW - 500) * 1000);
    // The reason is on the card, not in a note that goes away.
    expect(peekToasts()).toEqual([]);

    fireEvent.keyDown(field("a"), { key: "Enter" });
    await waitFor(() => expect(ids()).toEqual(["b"]));
    expect(wire.posts).toHaveLength(2);
  });

  it("whose Enter did not go is in the terminal's prompt: the card stays and says so, and offers no second copy", async () => {
    finished("a", 300, 500);
    wire.reply = () => json({ entered: false, enter_error: { status: 409, detail: "the screen moves" } });
    open();
    reply("a", "go on");
    await waitFor(() => expect(within(card("a")).getByTestId("kb-drive-caption").textContent).toContain("Written in the terminal, but not sent: the screen moves"));
    expect(field("a").value).toBe("");
    expect(ids()).toEqual(["a"]);
  });

  it("that may open a menu opens the terminal with it, not entered", async () => {
    finished("a", 300, 500);
    open();
    reply("a", "/model");
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals/a"));
    await waitFor(() => expect(wire.posts).toEqual([{ path: "/api/terms/a/paste", body: { text: "/model" } }]));
  });

  it("being written keeps its card while the agent goes on by itself, until the keyboard leaves", () => {
    finished("a", 300, 500);
    finished("b", 200, 500);
    open();
    act(() => field("a").focus());
    fireEvent.change(field("a"), { target: { value: "half a thou" } });
    now("a", { state: "working", holder: "agent", since_unix: NOW - 10 });
    bump();
    expect(ids()).toEqual(["a", "b"]);
    expect(document.activeElement).toBe(field("a"));
    expect(field("a").value).toBe("half a thou");
    act(() => field("b").focus());
    expect(ids()).toEqual(["b"]);
  });
});

describe("Seen", () => {
  it("leaves the mark a look leaves: the hub's mark and the number in the title go; Undo brings all of it back", async () => {
    finished("a", 300, 500);
    finished("b", 200, null);
    setMarks({ b: { asks: false, finishedUnseen: true } });
    setExtraAttention(1);
    open();
    expect(document.title).toBe("(1) To review · kb");
    await waitFor(() => expect(text("b")).toBe("answer of b"));
    act(() => within(card("a")).getByTestId("review-seen").focus());
    fireEvent.click(within(card("a")).getByTestId("review-seen"));
    expect(ids()).toEqual(["b"]);
    expect(document.activeElement).toBe(within(card("b")).getByTestId("review-seen"));

    fireEvent.click(within(card("b")).getByTestId("review-seen"));
    expect(ids()).toEqual([]);
    // The turn that was shown, so the conversation can say what is new after it.
    expect(readMark("s-b")).toEqual({ at: expect.any(Number), turn: mkTurn(1).id });
    expect(peekMarks()).toEqual({});
    expect(document.title).toBe("To review · kb");

    undo();
    expect(ids()).toEqual(["b"]);
    expect(readMark("s-b")).toBeNull();
    expect(peekMarks()).toEqual({ b: { asks: false, finishedUnseen: true } });
    expect(document.title).toBe("(1) To review · kb");
    // The one before it stays seen.
    expect(lookOf("a")).toBeGreaterThan(NOW * 1000);
  });

  it("Mark all as seen empties the page, and its Undo puts every mark back but one that was looked at since", () => {
    finished("a", 300, 500);
    finished("b", 200, 400);
    open();
    fireEvent.click(screen.getByTestId("review-all-seen"));
    expect(ids()).toEqual([]);
    expect(peekToasts().map((t) => t.msg)).toEqual(["Marked 2 as seen"]);
    act(() => writeMark("s-b", { at: Date.now() + 60_000, turn: null }));
    undo();
    expect(ids()).toEqual(["a"]);
    expect(lookOf("a")).toBe((NOW - 500) * 1000);
  });

  it("counts from the end of the turn at the earliest: a device whose clock is behind does not keep the card", () => {
    vi.spyOn(Date, "now").mockReturnValue((NOW - 4_000) * 1000);
    finished("a", 100, 5_000);
    open();
    fireEvent.click(within(card("a")).getByTestId("review-seen"));
    expect(ids()).toEqual([]);
    expect(lookOf("a")).toBe((NOW - 100) * 1000);
  });
});
