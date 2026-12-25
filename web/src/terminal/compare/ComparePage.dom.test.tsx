// @vitest-environment jsdom
//
// The page that compares answers through its real route, columns, conversation hooks and stores. The terminals list
// and the live rows are given; the daemon behind the text and the messages is a stub. Everything it says is invented.
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation, useParams } from "react-router-dom";
import type { Item } from "../../api/generated/Item";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { Turn } from "../../api/generated/Turn";

const m = vi.hoisted(() => ({
  admitted: true,
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
  live: { rows: [] as unknown[], loading: false, error: false },
}));
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  useIdentity: () => ({ terminal_admitted: m.admitted }) as never,
}));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../../hooks/useLiveSessions", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useLiveSessions")>()),
  useLiveSessions: () => m.live,
}));
const NOW = 1_000_000_000;
vi.mock("../../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));

import TerminalsCompareRoute from "../../routes/terminalsCompare";
import { resetConvTailBackoff } from "../../hooks/useConvTail";
import { makeServer, mkTurn, stubView } from "../convview/convTurnsFixture.testutil";
import { dropFocusIntent } from "../focusIntent";
import { LiveTerminal } from "../focusTestKit";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { opensAsConversation, resetOpenAsForTest } from "../openAs";
import { lineFact } from "../phone/lineFact";
import { askAgain } from "./askStore";
import { COMPARE_PATH, compareUrl } from "./compareUrl";
import { lastQuestion, noteQuestion } from "./lastQuestion";

const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const says = (text: string): Item => ({ item: "Prose", text });
const ask = (n: number, text: string): Turn => mkTurn(n, { items: [says(text)] });
const agent = (n: number, ...texts: string[]): Turn => mkTurn(n, { role: "assistant", items: texts.map(says) });
const QUESTION = "which one is faster?";

type View = (url: string | URL | Request) => Promise<unknown>;
const wire = {
  views: new Map<string, View>(),
  /** The terminals whose tail was read, one entry per read. */
  tails: [] as string[],
  tail: new Map<string, Record<string, unknown>>(),
  posts: [] as Array<{ path: string; body: unknown }>,
  refuse: new Set<string>(),
};

/** A terminal and its live row; its capture holds `turns` and ends `captured` seconds ago. */
function terminal(id: string, turns: Turn[], live: Partial<LiveStatusRow> = {}, term: Parameters<typeof mkTerm>[1] = {}, captured = 100): void {
  m.terms = { ...m.terms, terms: [...m.terms.terms, mkTerm(id, { label: id.toUpperCase(), ...term })] };
  m.live = { ...m.live, rows: [...m.live.rows, mkLive(`s-${id}`, { state: "waiting", holder: "human", since_unix: NOW - 100, term: id, ...live })] };
  wire.views.set(`s-${id}`, stubView(makeServer(turns, `${NOW - captured}-${turns.length}`)) as unknown as View);
}
const WORKS: Partial<LiveStatusRow> = { state: "working", holder: "agent" };
function now(id: string, live: Partial<LiveStatusRow>): void {
  m.live = { ...m.live, rows: (m.live.rows as LiveStatusRow[]).map((r) => (r.session_id === `s-${id}` ? { ...r, ...live } : r)) };
}
function tailOf(id: string, turns: Array<{ turn: Turn; open?: boolean }>, over: Record<string, unknown> = {}): void {
  wire.tail.set(id, {
    schema: "kb-conv-tail/1",
    available: true,
    session_id: `s-${id}`,
    turns: turns.map(({ turn, open = false }) => ({ ...turn, provisional: open, stable: true })),
    capture_newest_turn_id: null,
    next_from: 0,
    size: 1,
    gap: false,
    as_of_unix: NOW,
    ...over,
  });
}
const asked = (...ids: string[]): void => noteQuestion({ text: QUESTION, at: (NOW - 600) * 1000, asked: ids, columns: ids });

let bump: () => void = () => undefined;
function Where() {
  const l = useLocation();
  return <output data-testid="where">{l.pathname + l.search}</output>;
}
function Terminal() {
  return <LiveTerminal id={useParams().id ?? ""} />;
}
function Root({ qc, ids }: { qc: QueryClient; ids: string[] }) {
  const [, again] = useState(0);
  bump = () => act(() => again((n) => n + 1));
  return (
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[compareUrl(ids)]}>
        <Routes>
          <Route path={COMPARE_PATH} element={<TerminalsCompareRoute />} />
          <Route path="/terminals/:id" element={<Terminal />} />
          <Route path="/terminals" element={null} />
        </Routes>
        <Where />
      </MemoryRouter>
    </QueryClientProvider>
  );
}
function open(...ids: string[]): void {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
      const { pathname } = new URL(String(input), "http://kb.test");
      const id = pathname.split("/")[3];
      if (init?.method === "POST") {
        wire.posts.push({ path: pathname, body: typeof init.body === "string" ? JSON.parse(init.body) : null });
        return wire.refuse.has(id) ? json({ type: "urn:kb:errors:term-blocked", detail: "nothing was written" }, 409) : json({ entered: true });
      }
      if (/^\/api\/sessions\/[^/]+\/view$/.test(pathname)) return wire.views.get(id)!(input);
      if (pathname.endsWith("/conversation/tail")) {
        wire.tails.push(id);
        return json(wire.tail.get(id) ?? { schema: "kb-conv-tail/1", available: false, reason: "tail-unavailable" });
      }
      return json({}, 404);
    }),
  );
  render(<Root qc={new QueryClient({ defaultOptions: { queries: { retry: false } } })} ids={ids} />);
}

const column = (id: string): HTMLElement => screen.getAllByTestId("compare-column").find((c) => c.dataset.compareColumn === id)!;
const part = (id: string, what: string): HTMLElement | null => within(column(id)).queryByTestId(`compare-${what}`);
const text = (id: string): string | null => part(id, "text")?.textContent ?? null;
const box = (id: string): HTMLElement => column(id).querySelector<HTMLElement>("[data-compare-body]")!;
const where = (): string | null => screen.getByTestId("where").textContent;
const field = (): HTMLTextAreaElement => screen.getByTestId("compare-ask-text") as HTMLTextAreaElement;
function visible(v: "visible" | "hidden"): void {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => v });
  act(() => void document.dispatchEvent(new Event("visibilitychange")));
}

beforeEach(() => {
  localStorage.clear();
  askAgain.reset();
  resetConvTailBackoff();
  resetOpenAsForTest();
  dropFocusIntent();
  for (const id of ["a", "b", "c"]) lineFact.clear(id);
  m.admitted = true;
  m.terms = { terms: [], isLoading: false, isError: false };
  m.live = { rows: [], loading: false, error: false };
  Object.assign(wire, { views: new Map(), tails: [], tail: new Map(), posts: [], refuse: new Set() });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("which answer", () => {
  it("is the one to the question, which stands once above all columns; else the last one, and the column says so", async () => {
    terminal("a", [ask(0, QUESTION), agent(1, "looking"), agent(2, "**the first**")]);
    terminal("b", [ask(0, QUESTION), agent(1, "the second"), ask(2, "thanks"), agent(3, "welcome")]);
    terminal("c", [ask(0, "something else"), agent(1, "no idea")]);
    asked("a", "b", "c");
    open("a", "b", "c");
    await waitFor(() => expect([text("a"), text("b"), text("c")]).toEqual(["the first", "the second", "no idea"]));
    expect(column("a").querySelector("strong")?.textContent).toBe("the first");
    expect(screen.getAllByText(QUESTION)).toHaveLength(1);
    expect(part("a", "other")).toBeNull();
    expect(part("b", "other")?.textContent).toBe("The conversation went on after this answer.");
    expect(part("c", "other")?.textContent).toBe("Your question was not found in this conversation. This is the last answer.");
    expect(screen.getByTestId("compare-count").textContent).toBe("All 3 finished");
  });

  it("stands further up than what is loaded: it is looked for, and the last answer does not show meanwhile", async () => {
    const steps = Array.from({ length: 20 }, (_, i) => agent(i + 1, `step ${i + 1}`));
    terminal("a", [ask(0, QUESTION), ...steps, ask(21, "next"), ...Array.from({ length: 14 }, (_, i) => agent(i + 22, `later ${i}`))]);
    terminal("b", [ask(0, QUESTION), agent(1, "short")]);
    const view = wire.views.get("s-a")!;
    let arrive = (): void => undefined;
    const older = new Promise<void>((done) => (arrive = done));
    let ranges = 0;
    wire.views.set("s-a", async (url) => {
      // A window of older turns, not the end of the conversation the page starts with.
      if (String(url).includes("..")) {
        ranges += 1;
        await older;
      }
      return view(url);
    });
    asked("a", "b");
    open("a", "b");
    await waitFor(() => expect(ranges).toBe(1));
    await waitFor(() => expect(text("b")).toBe("short"));
    expect(text("a")).toBeNull();
    arrive();
    await waitFor(() => expect(text("a")).toBe("step 20"));
  });

  it("in a browser that does not know the question each column shows the last answer", async () => {
    terminal("a", [ask(0, QUESTION), agent(1, "one")]);
    terminal("b", [ask(0, QUESTION), agent(1, "two")]);
    open("a", "b");
    await waitFor(() => expect([text("a"), text("b")]).toEqual(["one", "two"]));
    expect(screen.getByTestId("compare-unknown")).toBeTruthy();
    expect(part("a", "other")).toBeNull();
  });

  it("an address with fewer than two terminals, and a caller who is not admitted, get no page", () => {
    open("a");
    expect(screen.getByTestId("compare-none")).toBeTruthy();
    cleanup();
    m.admitted = false;
    open("a", "b");
    expect(screen.getByText("Terminals are not enabled")).toBeTruthy();
  });
});

describe("a column without a plain answer", () => {
  it("that asks shows the question and leads to its terminal", async () => {
    terminal("a", [ask(0, QUESTION), agent(1, "so far")], { ...WORKS, blocked: true, request: { kind: "question", question: "Which branch?", options: ["main", "next"] } }, { blocked: true });
    terminal("b", [ask(0, QUESTION), agent(1, "done")]);
    asked("a", "b");
    open("a", "b");
    const asks = part("a", "asks")!;
    expect(asks.textContent).toContain("Which branch?");
    expect(within(asks).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["main", "next"]);
    expect(within(asks).getByTestId("compare-answer").getAttribute("href")).toBe("/terminals/a");
    await waitFor(() => expect(text("a")).toBe("so far"));
    expect(screen.getByTestId("compare-count").textContent).toBe("1 of 2 finished, 1 asks you something");
  });

  it("that ended, is gone or has no session says why; the answer of an ended one is still there", async () => {
    terminal("a", [ask(0, QUESTION), agent(1, "before the end")], {}, { session_id: null, pane_dead: true, exit_code: 1, ended: { reason: "exited", by: "self_exit", at_unix: NOW, exit_status: 1, forced: null, memory: null, freed_bytes_est: null, idle_secs: null, capture_flushed: null, dirty_cwd: null, resume: { available: true, unavailable: null, harness: "claude", cwd: "/w", renderer: null, resume_sid: "s-a" } } });
    terminal("b", [], {}, { session_id: null });
    asked("a", "b", "c");
    open("a", "b", "c");
    expect(part("a", "ended")?.textContent).toBe("This terminal has ended. Exited with code 1.");
    await waitFor(() => expect(text("a")).toBe("before the end"));
    expect(part("a", "go")?.textContent).toBe("Open the terminal");
    expect(part("b", "unbound")?.textContent).toMatch(/^No session is linked/);
    expect(part("c", "gone")?.textContent).toMatch(/^This terminal is gone/);
    expect(part("c", "go")).toBeNull();
    expect(wire.tails).toEqual([]);
  });

  it("that cannot be read says so and can be tried again", async () => {
    terminal("a", [ask(0, QUESTION), agent(1, "at last")]);
    terminal("b", [ask(0, QUESTION), agent(1, "done")]);
    const good = wire.views.get("s-a")!;
    wire.views.set("s-a", async () => json({}, 500));
    asked("a", "b");
    open("a", "b");
    await waitFor(() => expect(part("a", "failed")).toBeTruthy());
    expect(part("a", "copy")?.getAttribute("aria-disabled")).toBe("true");
    wire.views.set("s-a", good);
    fireEvent.click(within(part("a", "failed")!).getByRole("button"));
    await waitFor(() => expect(text("a")).toBe("at last"));
  });
});

describe("while it is written", () => {
  const advance = async (ms: number): Promise<void> => {
    await act(async () => {
      await vi.advanceTimersByTimeAsync(ms);
    });
  };
  const reads = (id: string): number => wire.tails.filter((t) => t === id).length;

  it("the answer grows; the columns that work are read at one pace, none that is done, none while hidden, and none at the end", async () => {
    vi.useFakeTimers();
    visible("visible");
    terminal("a", [ask(0, "earlier"), agent(1, "old")], WORKS, {}, 900);
    terminal("b", [ask(0, "earlier"), agent(1, "old")], WORKS, {}, 900);
    terminal("c", [ask(0, QUESTION), agent(1, "done")]);
    tailOf("a", [{ turn: ask(2, QUESTION) }, { turn: agent(3, "half"), open: true }]);
    tailOf("b", [{ turn: ask(2, QUESTION) }]);
    asked("a", "b", "c");
    open("a", "b", "c");
    await advance(500);
    expect([reads("a"), reads("b"), reads("c")]).toEqual([1, 1, 0]);
    expect(text("a")).toBe("half");
    expect(part("a", "growing")).toBeTruthy();
    expect(part("a", "copy")?.getAttribute("aria-disabled")).toBe("true");
    expect(part("b", "notext")?.textContent).toMatch(/has written no text yet/);
    expect(part("c", "copy")?.getAttribute("aria-disabled")).toBeNull();

    // The text of a message that is being written is read every second; the other column keeps its pace.
    tailOf("b", [{ turn: ask(2, QUESTION) }], { writing: { secs: 2, blocks: [{ kind: "text", text: "It is " }] } });
    await advance(3_000);
    expect([reads("a"), reads("b"), reads("c")]).toEqual([2, 2, 0]);
    expect(text("b")?.trim()).toBe("It is");
    await advance(3_000);
    expect([reads("a"), reads("b"), reads("c")]).toEqual([3, 5, 0]);

    visible("hidden");
    await advance(30_000);
    expect([reads("a"), reads("b")]).toEqual([3, 5]);

    // Both end their turn: one last read each, and then nothing more.
    visible("visible");
    await advance(100);
    const before = [reads("a"), reads("b")];
    tailOf("a", [{ turn: ask(2, QUESTION) }, { turn: agent(3, "half and the rest") }]);
    tailOf("b", [{ turn: ask(2, QUESTION) }, { turn: agent(3, "It is this one") }]);
    for (const id of ["a", "b"]) now(id, { state: "waiting", holder: "human", since_unix: NOW - 5 });
    bump();
    await advance(200);
    expect([text("a"), text("b")]).toEqual(["half and the rest", "It is this one"]);
    expect(part("a", "growing")).toBeNull();
    expect(part("a", "copy")?.getAttribute("aria-disabled")).toBeNull();
    expect([reads("a"), reads("b")]).toEqual([before[0] + 1, before[1] + 1]);
    await advance(60_000);
    expect([reads("a"), reads("b"), reads("c")]).toEqual([before[0] + 1, before[1] + 1, 0]);
  });
});

describe("Ask all again", () => {
  it("goes to each once and only while it is free; the columns then wait for its answers, and one that was refused says so", async () => {
    terminal("a", [ask(0, QUESTION), agent(1, "one")]);
    terminal("b", [ask(0, QUESTION), agent(1, "two")]);
    terminal("c", [ask(0, QUESTION), agent(1, "three")]);
    wire.refuse.add("c");
    asked("a", "b", "c");
    open("a", "b", "c");
    await waitFor(() => expect(text("c")).toBe("three"));
    fireEvent.change(field(), { target: { value: "and why?" } });
    expect(screen.getByTestId("compare-ask-send").textContent).toBe("Ask all 3");
    fireEvent.keyDown(field(), { key: "Enter" });
    await waitFor(() => expect(screen.getByTestId("compare-ask-said").textContent).toBe("Sent to 2. 1 not sent."));
    const body = { text: "and why?", enter: true, if_free: true };
    expect(wire.posts.sort((x, y) => x.path.localeCompare(y.path))).toEqual(["a", "b", "c"].map((id) => ({ path: `/api/terms/${id}/paste`, body })));
    expect(screen.getByTestId("compare-question").textContent).toContain("and why?");
    await waitFor(() => expect(part("a", "waiting")).toBeTruthy());
    expect(text("a")).toBeNull();
    expect(part("c", "sent")?.textContent).toBe("Not sent. It asks something. Answer that first.");
    await waitFor(() => expect(part("c", "other")?.textContent).toBe("This question was not sent here. This is the last answer."));

    // Only the refused one is tried again, and the question keeps its time.
    const { at } = lastQuestion()!;
    wire.refuse.clear();
    wire.posts = [];
    expect(screen.getByTestId("compare-ask-send").textContent).toBe("Try again (1)");
    fireEvent.click(screen.getByTestId("compare-ask-send"));
    await waitFor(() => expect(screen.getByTestId("compare-ask-said").textContent).toBe("Sent to 3."));
    expect(wire.posts.map((p) => p.path)).toEqual(["/api/terms/c/paste"]);
    expect(lastQuestion()).toEqual({ text: "and why?", at, asked: ["a", "b", "c"], columns: ["a", "b", "c"] });
    expect(field().value).toBe("");
  });
});

describe("getting about", () => {
  const two = (): void => {
    terminal("a", [ask(0, QUESTION), agent(1, "one")]);
    terminal("b", [ask(0, QUESTION), agent(1, "two")]);
    asked("a", "b");
    open("a", "b");
  };

  it("arrows go from column to column, from the field Escape goes to the column, from there it goes back", () => {
    two();
    fireEvent.keyDown(document.body, { key: "ArrowRight" });
    expect(document.activeElement).toBe(box("a"));
    fireEvent.keyDown(box("a"), { key: "ArrowRight" });
    expect(document.activeElement).toBe(box("b"));
    fireEvent.keyDown(box("b"), { key: "ArrowRight" });
    expect(document.activeElement).toBe(box("b"));
    act(() => field().focus());
    fireEvent.keyDown(field(), { key: "ArrowLeft" });
    expect(document.activeElement).toBe(field());
    fireEvent.keyDown(field(), { key: "Escape" });
    expect(document.activeElement).toBe(box("b"));
    expect(where()).toBe("/terminals/_compare?t=a,b");
    fireEvent.keyDown(box("b"), { key: "Escape" });
    // Nothing of this app is behind it: the Terminals page.
    expect(where()).toBe("/terminals");
  });

  it("Go on here opens the terminal as its conversation, with the keyboard", async () => {
    two();
    act(() => part("b", "go")!.focus());
    fireEvent.click(part("b", "go")!);
    expect(where()).toBe("/terminals/b");
    expect(opensAsConversation("b")).toBe(true);
    expect(opensAsConversation("a")).toBe(false);
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("input-b")));
  });

  it("the columns scroll on their own until Scroll together is on", () => {
    two();
    box("a").scrollTop = 40;
    fireEvent.scroll(box("a"));
    expect(box("b").scrollTop).toBe(0);
    fireEvent.click(screen.getByRole("switch", { name: "Scroll together" }));
    expect(box("b").scrollTop).toBe(40);
    fireEvent.scroll(box("b"));
    box("a").scrollTop = 90;
    fireEvent.scroll(box("a"));
    expect(box("b").scrollTop).toBe(90);
  });

  it("on a phone one column can be reached at a time, and a tap on a name goes to it", () => {
    vi.stubGlobal("matchMedia", (q: string) => ({ matches: true, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }));
    two();
    expect(screen.queryByRole("switch")).toBeNull();
    expect([column("a").hasAttribute("inert"), column("b").hasAttribute("inert")]).toEqual([false, true]);
    const tabs = within(screen.getByRole("navigation", { name: "Terminals that are compared" })).getAllByRole("button");
    expect(tabs.map((t) => t.textContent)).toEqual([expect.stringContaining("A"), expect.stringContaining("B")]);
    expect(tabs[0].textContent).toContain("idle");
    fireEvent.click(tabs[1]);
    expect([column("a").hasAttribute("inert"), column("b").hasAttribute("inert")]).toEqual([true, false]);
    expect(tabs[1].getAttribute("aria-current")).toBe("true");
  });
});
