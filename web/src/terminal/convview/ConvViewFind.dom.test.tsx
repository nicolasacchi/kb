// @vitest-environment jsdom
// CVFIND - the find slot: two result groups, the gap load before a jump, the opt-in
// turns=all load, keys, Esc and the highlight hand-off. The server is a synthetic
// in-memory `/view` (content invented); the hooks and the component are real.

import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactElement } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { Turn } from "../../api/generated/Turn";
import type { ConvMatch } from "../../api/generated/ConvMatch";
import { convTurnsKey, OPEN_TURNS } from "../../hooks/useConvTurns";
import { NO_HIGHLIGHT } from "./ConvText";
import { ConvViewFind, placeActiveMark } from "./ConvViewFind";
import { makeServer, mkTurn, stubView, type FakeServer } from "./convTurnsFixture.testutil";
import type { ConvTurnsValue } from "./mergeTurns";

const SID = "sid-1";
const idOf = (n: number): string => `t-${String(n).padStart(12, "0")}`;

function toolTurn(ordinal: number, raw: string): Turn {
  return mkTurn(ordinal, {
    role: "assistant",
    items: [
      {
        item: "ToolCall",
        name: "Bash",
        kind: "other",
        headline: "run a thing",
        input_view: { kind: "Small", pretty: "" },
        result: { preview: "done", is_error: false, raw },
        unpaired: false,
        path_for_link: null,
      },
    ],
  });
}

function session(): Turn[] {
  const t = Array.from({ length: 100 }, (_, i) => mkTurn(i, { items: [{ item: "Prose", text: `turn ${i}` }] }));
  t[3] = mkTurn(3, { items: [{ item: "Prose", text: "an early prompt about the quokka" }] });
  t[70] = mkTurn(70, { items: [{ item: "Prose", text: "a later quokka question" }] });
  t[90] = mkTurn(90, { items: [{ item: "Prose", text: "the last quokka mention" }] });
  t[80] = toolTurn(80, "output line with ZEBRA-ONLY-IN-RAW inside");
  return t;
}

interface Rig {
  srv: FakeServer;
  log: string[];
  finds: Map<string, ConvMatch[]>;
  /** Hold a find answer until released. */
  hold: { find?: Promise<void>; all?: boolean };
}

function install(turns: Turn[]): Rig {
  const srv = makeServer(turns, "g1");
  const base = stubView(srv);
  const rig: Rig = { srv, log: [], finds: new Map(), hold: {} };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request, init?: { signal?: AbortSignal }) => {
      const url = new URL(String(input), "http://x");
      rig.log.push(url.pathname + url.search);
      const q = url.searchParams.get("conv_q");
      if (q !== null) {
        if (rig.hold.find) await rig.hold.find;
        const matches = rig.finds.get(q) ?? [];
        const body = {
          conversation: {
            schema: "conversation/1",
            total: 0,
            from: null,
            next_cursor: null,
            capture_gen: "g1",
            unchanged: false,
            rows: [],
            find: { q, scope: "all", total_matches: matches.length, truncated: false, matches },
          },
        };
        return { ok: true, status: 200, json: async () => body };
      }
      if (rig.hold.all && url.searchParams.get("turns") === "all") {
        await new Promise<void>((_, reject) => {
          init?.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
        });
      }
      return base(input);
    }),
  );
  return rig;
}

const match = (n: number, id = idOf(n)): ConvMatch => ({ n, id, field: "prompt", excerpt: `excerpt for turn ${n}` });

interface Harness {
  qc: QueryClient;
  onHighlight: ReturnType<typeof vi.fn>;
  jumpTo: ReturnType<typeof vi.fn>;
  outerKey: ReturnType<typeof vi.fn>;
  unmount(): void;
  input(): HTMLInputElement;
}

function mount(jump: (id: string) => boolean = () => true, liveTurns?: readonly Turn[]): Harness {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const onHighlight = vi.fn();
  const jumpTo = vi.fn(jump);
  const outerKey = vi.fn();
  const ui = (): ReactElement => (
    <QueryClientProvider client={qc}>
      <div className="kb-term">
        <textarea className="xterm-helper-textarea" data-testid="xterm" />
        <div data-kb-convview="" onKeyDown={outerKey}>
          <input data-testid="other-input" />
          <ConvViewFind sid={SID} onHighlight={onHighlight} jumpTo={jumpTo} liveTurns={liveTurns} />
          <div data-testid="convview-scroll" tabIndex={-1} />
        </div>
      </div>
    </QueryClientProvider>
  );
  const r = render(ui());
  return { qc, onHighlight, jumpTo, outerKey, unmount: r.unmount, input: () => screen.getByTestId("convview-find-input") as HTMLInputElement };
}

/** The phone's find beside what the phone layout has around it: xterm's read-only textarea first, then the proxy when direct typing is on. */
function mountPhone(direct: boolean): void {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <div className="kb-term">
        <div className="xterm">
          <textarea className="xterm-helper-textarea" data-testid="xterm" readOnly inputMode="none" />
        </div>
        {direct ? <textarea data-kb-term-input="" data-testid="proxy" /> : null}
        <div data-kb-convview="">
          <ConvViewFind sid={SID} onHighlight={vi.fn()} jumpTo={vi.fn(() => true)} phone />
          <div data-testid="convview-scroll" tabIndex={-1} />
        </div>
      </div>
    </QueryClientProvider>,
  );
}

const type = (h: Harness, v: string): void => {
  act(() => h.input().focus());
  fireEvent.change(h.input(), { target: { value: v } });
};
const spec = (c: string): string | null => new URL(c, "http://x").searchParams.get("turns");
const findCalls = (rig: Rig): string[] => rig.log.filter((c) => new URL(c, "http://x").searchParams.has("conv_q"));
const allCalls = (rig: Rig): string[] => rig.log.filter((c) => spec(c) === "all");
const rangeCalls = (rig: Rig): string[] => rig.log.filter((c) => /^\d+\.\.\d+$/.test(spec(c) ?? ""));
const lastHl = (h: Harness) => h.onHighlight.mock.calls[h.onHighlight.mock.calls.length - 1]?.[0];

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("ConvViewFind", () => {
  it("fires nothing for one character and one request after the debounce for two", async () => {
    const rig = install(session());
    rig.finds.set("qu", [match(3)]);
    const h = mount();
    type(h, "q");
    await new Promise((r) => setTimeout(r, 450));
    expect(findCalls(rig)).toHaveLength(0);
    type(h, "qu");
    await new Promise((r) => setTimeout(r, 100));
    expect(findCalls(rig)).toHaveLength(0);
    await waitFor(() => expect(findCalls(rig)).toHaveLength(1), { timeout: 3000 });
    expect(new URL(findCalls(rig)[0], "http://x").searchParams.get("conv_q")).toBe("qu");
  });

  it("lists group 1 without any turns=all request", async () => {
    const rig = install(session());
    rig.finds.set("quokka", [match(3), match(70)]);
    const h = mount();
    type(h, "quokka");
    await waitFor(() => expect(screen.getAllByTestId("convview-find-g1-hit")).toHaveLength(2), { timeout: 3000 });
    expect(screen.getByTestId("convview-find-g1").textContent).toContain("Prompts, answers, asks (whole session)");
    expect(allCalls(rig)).toHaveLength(0);
    expect(screen.queryByTestId("convview-find-g2-head")).toBeNull();
    expect(screen.getByTestId("convview-find-tools")).toBeTruthy();
  });

  it("a hit older than the held window loads the gap BEFORE it jumps, into the view's own cache", async () => {
    const rig = install(session());
    rig.finds.set("quokka", [match(3)]);
    const callsAtJump: string[][] = [];
    const h = mount((id) => {
      callsAtJump.push([...rig.log]);
      return id === idOf(3);
    });
    type(h, "quokka");
    const hit = await screen.findByTestId("convview-find-g1-hit", {}, { timeout: 3000 });
    // The view holds the small open window only.
    await waitFor(() => expect(h.qc.getQueryData<ConvTurnsValue>(convTurnsKey(SID))?.windows[0]?.from).toBe(100 - OPEN_TURNS));
    fireEvent.click(hit);
    await waitFor(() => expect(h.jumpTo).toHaveBeenCalledWith(idOf(3)), { timeout: 4000 });
    const ranges = callsAtJump[0].filter((c) => /^\d+\.\.\d+$/.test(spec(c) ?? ""));
    expect(ranges.length).toBeGreaterThan(0);
    expect(rangeCalls(rig).map((c) => spec(c))).toContain("0..7");
    const v = h.qc.getQueryData<ConvTurnsValue>(convTurnsKey(SID));
    expect(v?.windows[0].from).toBe(0);
    expect(v?.windows.flatMap((w) => w.turns).some((t) => t.ordinal === 3)).toBe(true);
    expect(allCalls(rig)).toHaveLength(0);
    await waitFor(() => expect(lastHl(h)).toEqual({ query: "quokka", activeKey: `${idOf(3)}:0` }));
  });

  it("a turn the view does not show says so on the row and never throws", async () => {
    const rig = install(session());
    rig.finds.set("quokka", [match(70)]);
    const h = mount(() => false);
    type(h, "quokka");
    fireEvent.click(await screen.findByTestId("convview-find-g1-hit", {}, { timeout: 3000 }));
    await screen.findByText("Turn not shown in this view");
  });

  it("group 2 appears only after the button, with one turns=all, the coverage and the raw-only hit", async () => {
    const rig = install(session());
    rig.finds.set("zebra-only-in-raw", [match(3)]);
    const h = mount();
    type(h, "zebra-only-in-raw");
    await screen.findByTestId("convview-find-tools", {}, { timeout: 3000 });
    // Group 1 answered (a different hit) and group 2 does not exist yet.
    expect(screen.queryByTestId("convview-find-g2-hit")).toBeNull();
    fireEvent.click(screen.getByTestId("convview-find-tools"));
    const g2 = await screen.findByTestId("convview-find-g2-hit", {}, { timeout: 4000 });
    expect(allCalls(rig)).toHaveLength(1);
    expect(g2.getAttribute("data-field")).toBe("raw");
    expect(screen.getByTestId("convview-find-g2-head").textContent).toContain("Tool output and other text (100 of 100 turns loaded)");
    // Never merged: group 1 still lists its own row.
    await waitFor(() => expect(screen.getAllByTestId("convview-find-g1-hit")).toHaveLength(1), { timeout: 3000 });
    fireEvent.click(g2);
    await waitFor(() => expect(h.jumpTo).toHaveBeenCalledWith(idOf(80)));
    await waitFor(() => expect(lastHl(h)?.activeKey).toBe(`${idOf(80)}:0:raw`));
  });

  it("CVRICH1: a match in the agent's thinking is a group 2 hit that says so, and jumps to the thinking row", async () => {
    const turns = session();
    turns[85] = mkTurn(85, {
      role: "assistant",
      items: [
        { item: "Thinking", empty: false, len: 40, text: "Weigh it first.\nAn OKAPI-ONLY-IN-THOUGHT note." },
        { item: "Prose", text: "the answer" },
      ],
    });
    install(turns);
    const h = mount();
    type(h, "okapi-only-in-thought");
    fireEvent.click(await screen.findByTestId("convview-find-tools", {}, { timeout: 3000 }));
    const hit = await screen.findByTestId("convview-find-g2-hit", {}, { timeout: 4000 });
    expect(hit.getAttribute("data-field")).toBe("thinking");
    expect(hit.querySelector(".kb-convfind__ord")?.textContent).toBe("#85 thinking");
    expect(hit.textContent).toContain("OKAPI-ONLY-IN-THOUGHT");
    fireEvent.click(hit);
    await waitFor(() => expect(h.jumpTo).toHaveBeenCalledWith(idOf(85)));
    // The active key is the thinking row's own, so the list holds that row open.
    await waitFor(() => expect(lastHl(h)?.activeKey).toBe(`${idOf(85)}:0`));
  });

  it("a turn that arrives stubbed after the turns=all load is read whole and searched (coverage stays true)", async () => {
    const turns = [...session(), toolTurn(100, "late output with NEEDLE-IN-STUB-BODY inside")];
    const rig = install(turns);
    rig.srv.turns = turns.slice(0, 100);
    const h = mount();
    type(h, "needle-in-stub-body");
    fireEvent.click(await screen.findByTestId("convview-find-tools", {}, { timeout: 3000 }));
    await waitFor(() => expect(screen.getByTestId("convview-find-g2-head").textContent).toContain("(100 of 100 turns loaded)"), {
      timeout: 4000,
    });
    // A capture refresh: the server grows by one turn whose big result arrives as a lean stub.
    rig.srv.turns = turns;
    const stub = toolTurn(100, "");
    const call = (stub.items[0] as { result: Record<string, unknown> }).result;
    call.raw_truncated = true;
    call.raw_bytes = 9000;
    act(() => {
      h.qc.setQueryData<ConvTurnsValue>(convTurnsKey(SID), (prev) => {
        const cur = prev as ConvTurnsValue;
        const last = cur.windows[cur.windows.length - 1];
        return { ...cur, total: 101, windows: [...cur.windows.slice(0, -1), { ...last, to: 100, turns: [...last.turns, stub] }] };
      });
    });
    // The stub is read whole (full shape, no lean token) and its body becomes searchable.
    await waitFor(() => expect(rig.log.some((c) => spec(c) === "100..100")).toBe(true), { timeout: 4000 });
    const fill = rig.log.find((c) => spec(c) === "100..100") as string;
    expect(new URL(fill, "http://x").searchParams.get("fields")).not.toContain("lean");
    const hit = await screen.findByTestId("convview-find-g2-hit", {}, { timeout: 4000 });
    expect(hit.getAttribute("data-field")).toBe("raw");
    expect(screen.getByTestId("convview-find-g2-head").textContent).toContain("(101 of 101 turns loaded)");
  });

  it("a stub that a live tail turn replaces is searched via the live copy and never read whole", async () => {
    const turns = [...session(), toolTurn(100, "late output with NEEDLE-IN-LIVE-BODY inside")];
    const rig = install(turns);
    rig.srv.turns = turns.slice(0, 100);
    // The live tail already carries turn 100 whole; the capture refresh below brings it as a stub.
    const h = mount(undefined, [toolTurn(100, "late output with NEEDLE-IN-LIVE-BODY inside")]);
    type(h, "needle-in-live-body");
    fireEvent.click(await screen.findByTestId("convview-find-tools", {}, { timeout: 3000 }));
    await waitFor(
      () => expect(screen.getByTestId("convview-find-g2-head").textContent).toContain("(101 of 101 turns loaded, includes 1 live turn)"),
      { timeout: 4000 },
    );
    rig.srv.turns = turns;
    const stub = toolTurn(100, "");
    const call = (stub.items[0] as { result: Record<string, unknown> }).result;
    call.raw_truncated = true;
    call.raw_bytes = 9000;
    act(() => {
      h.qc.setQueryData<ConvTurnsValue>(convTurnsKey(SID), (prev) => {
        const cur = prev as ConvTurnsValue;
        const last = cur.windows[cur.windows.length - 1];
        return { ...cur, total: 101, windows: [...cur.windows.slice(0, -1), { ...last, to: 100, turns: [...last.turns, stub] }] };
      });
    });
    // The replaced stub is counted as searchable (captured 101, no live extra) ...
    await waitFor(
      () => {
        const head = screen.getByTestId("convview-find-g2-head").textContent ?? "";
        expect(head).toContain("(101 of 101 turns loaded)");
        expect(head).not.toContain("includes");
      },
      { timeout: 4000 },
    );
    // ... and never sent to loadFull, however long the fill effect has had.
    await new Promise((r) => window.setTimeout(r, 400));
    expect(rig.log.some((c) => spec(c) === "100..100")).toBe(false);
    const hit = await screen.findByTestId("convview-find-g2-hit", {}, { timeout: 4000 });
    expect(hit.getAttribute("data-field")).toBe("raw");
  });

  it("Cancel aborts the all-turns load and leaves group 2 closed", async () => {
    const rig = install(session());
    rig.hold.all = true;
    const h = mount();
    type(h, "quokka");
    fireEvent.click(await screen.findByTestId("convview-find-tools", {}, { timeout: 3000 }));
    const cancel = await screen.findByTestId("convview-find-cancel");
    expect(screen.getByTestId("convview-find-progress").textContent).toContain("Loading every turn");
    fireEvent.click(cancel);
    await waitFor(() => expect(screen.queryByTestId("convview-find-progress")).toBeNull());
    expect(screen.getByTestId("convview-find-tools")).toBeTruthy();
    expect(screen.queryByTestId("convview-find-g2-head")).toBeNull();
    // The held cache is still the tail window.
    expect(h.qc.getQueryData<ConvTurnsValue>(convTurnsKey(SID))?.windows).toHaveLength(1);
  });

  it("typing another character does not cancel the all-turns load", async () => {
    const rig = install(session());
    rig.hold.all = true;
    const h = mount();
    type(h, "quokka");
    fireEvent.click(await screen.findByTestId("convview-find-tools", {}, { timeout: 3000 }));
    await screen.findByTestId("convview-find-cancel");
    type(h, "quokkas");
    await new Promise((r) => window.setTimeout(r, 400));
    expect(screen.queryByTestId("convview-find-progress")).not.toBeNull();
  });

  it("Enter and Shift+Enter step through group 1 with wrap and hand the active key to onHighlight", async () => {
    const rig = install(session());
    rig.finds.set("quokka", [match(70), match(90)]);
    const h = mount();
    type(h, "quokka");
    await screen.findAllByTestId("convview-find-g1-hit", {}, { timeout: 3000 });
    const key = (shift = false) => fireEvent.keyDown(h.input(), { key: "Enter", shiftKey: shift });
    key();
    await waitFor(() => expect(screen.getByTestId("convview-find-count").textContent).toBe("1 of 2"));
    await waitFor(() => expect(lastHl(h)?.activeKey).toBe(`${idOf(70)}:0`));
    key();
    await waitFor(() => expect(screen.getByTestId("convview-find-count").textContent).toBe("2 of 2"));
    await waitFor(() => expect(lastHl(h)?.activeKey).toBe(`${idOf(90)}:0`));
    key();
    await waitFor(() => expect(screen.getByTestId("convview-find-count").textContent).toBe("1 of 2"));
    key(true);
    await waitFor(() => expect(screen.getByTestId("convview-find-count").textContent).toBe("2 of 2"));
    await waitFor(() => expect(lastHl(h)?.activeKey).toBe(`${idOf(90)}:0`));
  });

  it("/ focuses the input from the view but not from another text field", () => {
    install(session());
    const h = mount();
    const other = screen.getByTestId("other-input");
    act(() => other.focus());
    fireEvent.keyDown(other, { key: "/" });
    expect(document.activeElement).toBe(other);
    const view = document.querySelector("[data-kb-convview]")!;
    fireEvent.keyDown(view, { key: "/" });
    expect(document.activeElement).toBe(h.input());
  });

  it("Esc clears and does not bubble; the turn list gets the focus, so the next Esc closes the view", async () => {
    const rig = install(session());
    rig.finds.set("quokka", [match(70)]);
    const h = mount();
    type(h, "quokka");
    await screen.findByTestId("convview-find-g1-hit", {}, { timeout: 3000 });
    await waitFor(() => expect(lastHl(h)?.query).toBe("quokka"));
    fireEvent.keyDown(h.input(), { key: "Escape" });
    expect(h.outerKey).not.toHaveBeenCalled();
    expect(h.input().value).toBe("");
    expect(screen.queryByTestId("convview-find-panel")).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId("convview-scroll"));
    await waitFor(() => expect(lastHl(h)).toEqual(NO_HIGHLIGHT));
  });

  it("Esc on an empty query does the same", () => {
    install(session());
    const h = mount();
    act(() => h.input().focus());
    fireEvent.keyDown(h.input(), { key: "Escape" });
    expect(h.outerKey).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(screen.getByTestId("convview-scroll"));
  });

  it("unmounting sends NO_HIGHLIGHT", async () => {
    const rig = install(session());
    rig.finds.set("quokka", [match(70)]);
    const h = mount();
    type(h, "quokka");
    await waitFor(() => expect(lastHl(h)?.query).toBe("quokka"), { timeout: 3000 });
    h.unmount();
    expect(lastHl(h)).toEqual(NO_HIGHLIGHT);
  });

  it("an answer for a superseded query is dropped", async () => {
    const rig = install(session());
    rig.finds.set("quokka", [match(70)]);
    rig.finds.set("quokkas", [match(90)]);
    let release!: () => void;
    rig.hold.find = new Promise<void>((r) => {
      release = r;
    });
    const h = mount();
    type(h, "quokka");
    await waitFor(() => expect(findCalls(rig)).toHaveLength(1), { timeout: 3000 });
    type(h, "quokkas");
    rig.hold.find = undefined;
    await waitFor(() => expect(screen.getAllByTestId("convview-find-g1-hit")).toHaveLength(1), { timeout: 3000 });
    release();
    await new Promise((r) => setTimeout(r, 50));
    const rows = screen.getAllByTestId("convview-find-g1-hit");
    expect(rows).toHaveLength(1);
    expect(rows[0].textContent).toContain("#90");
  });
});

describe("ConvViewFind on the phone: where the keyboard goes when find lets it go", () => {
  const open = (): HTMLInputElement => {
    fireEvent.click(screen.getByTestId("convview-find-open"));
    const input = screen.getByTestId("convview-find-input") as HTMLInputElement;
    act(() => input.focus());
    return input;
  };

  it("Close find and Esc give it to the direct-typing proxy, never to xterm's read-only textarea that comes before it", () => {
    install(session());
    mountPhone(true);
    open();
    fireEvent.click(screen.getByTestId("convview-find-close"));
    expect(document.activeElement).toBe(screen.getByTestId("proxy"));
    fireEvent.keyDown(open(), { key: "Escape" });
    expect(document.activeElement).toBe(screen.getByTestId("proxy"));
  });

  it("with direct typing off nothing can type: the turn list takes it, as on the desktop, not the read-only textarea", () => {
    install(session());
    mountPhone(false);
    open();
    fireEvent.click(screen.getByTestId("convview-find-close"));
    expect(document.activeElement).toBe(screen.getByTestId("convview-scroll"));
    fireEvent.keyDown(open(), { key: "Escape" });
    expect(document.activeElement).toBe(screen.getByTestId("convview-scroll"));
  });
});

describe("the active mark after a jump", () => {
  /** A list 400 px high; `markAt` is where the mark stands in the list's content. */
  function list(markAt: number, max = 10_000): { root: HTMLElement; sc: HTMLElement; move: (to: number) => void; writes: () => number } {
    document.body.innerHTML = '<div data-kb-convview><i></i><div data-testid="convview-scroll"><mark data-active="true"></mark></div></div>';
    const sc = document.querySelector<HTMLElement>('[data-testid="convview-scroll"]')!;
    let at = markAt;
    let top = 0;
    let writes = 0;
    Object.defineProperty(sc, "clientHeight", { value: 400 });
    Object.defineProperty(sc, "scrollTop", {
      get: () => top,
      set: (v: number) => {
        writes += 1;
        top = Math.min(max, Math.max(0, v));
      },
    });
    const rect = (y: number): DOMRect => ({ top: y }) as DOMRect;
    sc.getBoundingClientRect = () => rect(50);
    sc.querySelector("mark")!.getBoundingClientRect = () => rect(50 + at - top);
    return { root: document.querySelector("i")!, sc, move: (to) => (at = to), writes: () => writes };
  }
  afterEach(() => {
    vi.useRealTimers();
    document.body.innerHTML = "";
  });

  it("is put in its place again when the list measures its rows after the first try", () => {
    vi.useFakeTimers();
    const l = list(900);
    placeActiveMark(() => l.root);
    vi.advanceTimersByTime(80);
    expect(l.sc.scrollTop).toBe(800);
    l.move(765);
    vi.advanceTimersByTime(1000);
    expect(l.sc.scrollTop).toBe(665);
    expect(l.writes()).toBe(2);
  });

  it("stops at the end of the list, and stops trying for a mark that never comes", () => {
    vi.useFakeTimers();
    const end = list(900, 700);
    placeActiveMark(() => end.root);
    vi.advanceTimersByTime(1000);
    expect(end.sc.scrollTop).toBe(700);
    expect(end.writes()).toBe(2);
    let asked = 0;
    placeActiveMark(() => {
      asked += 1;
      return null;
    });
    vi.advanceTimersByTime(5000);
    expect(asked).toBe(6);
  });
});
