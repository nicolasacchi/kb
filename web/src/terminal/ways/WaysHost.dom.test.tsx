// @vitest-environment jsdom
// WAYS-BUTTON - the sheet of one of the person's messages and the line after an act, in the one host of a terminal's
// pane. The daemon is faked at `fetch`; everything between a press and its request is real.
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useContext, useEffect, type ReactElement } from "react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TermWayPlan } from "../../api/generated/TermWayPlan";
import type { TermWayStep } from "../../api/generated/TermWayStep";
import type { TermWayWhy } from "../../api/generated/TermWayWhy";
import type { Turn } from "../../api/generated/Turn";
import type { TermRow } from "../../api/terms";
import { mkWay } from "../../lib/sessionWays.testutil";
import { __resetToasts, peekToasts } from "../../lib/toast";

const fake = vi.hoisted(() => ({ rows: [] as unknown[], turns: [] as unknown[], loadedFrom: 0, gen: "g", loadOlder: vi.fn(async () => undefined) }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: fake.rows, loading: false }) }));
vi.mock("../../hooks/useConvTurns", async (o) => ({
  ...(await o<typeof import("../../hooks/useConvTurns")>()),
  useConvTurns: () => ({
    value: { total: fake.turns.length, captureGen: fake.gen, windows: [{ from: 0, to: fake.turns.length, turns: fake.turns }] },
    query: { isPending: false, isError: false },
    loadedFrom: fake.loadedFrom,
    loadOlder: fake.loadOlder,
  }),
}));

import { mkTurn } from "../convview/convTurnsFixture.testutil";
import { tellQuotePlace, type QuotePlace } from "../quote/quotePlace";
import { FromHereContext, WaysHereContext, WaysMenuContext } from "./context";
import { resetPressedForTest } from "./pressed";
import { mkNo, mkPlan, mkStep, mkTermRow, REASONS, stubScreen } from "./ways.testutil";
import { WaysHost } from "./WaysHost";
import { FROM_EARLIER, PUT, RETURN } from "./waysModel";
import { WayStartLine } from "./WayStartLine";

interface Call {
  method: string;
  path: string;
  json: Record<string, unknown> | null;
}
interface Refusal {
  status: number;
  detail: string;
  term?: string;
}
const daemon = {
  calls: [] as Call[],
  plan: mkPlan() as TermWayPlan,
  step: null as TermWayStep | null,
  no: null as Refusal | null,
  /** Held back answers of a press. */
  gate: null as Promise<void> | null,
};
const posts = (op: string): Array<Record<string, unknown> | null> => daemon.calls.filter((c) => c.method === "POST" && c.path === `/api/terms${op}`).map((c) => c.json);

const answer = (json: unknown, status = 200): Response => new Response(JSON.stringify(json), { status, headers: { "Content-Type": "application/json" } });

function rig(): void {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string, init: RequestInit = {}) => {
      const url = new URL(input, "http://x");
      const method = init.method ?? "GET";
      const json = typeof init.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : null;
      daemon.calls.push({ method, path: url.pathname, json });
      if (method === "GET" && url.pathname === "/api/terms/way") return answer(daemon.plan);
      if (method === "GET" && url.pathname.endsWith("/way")) return daemon.step === null ? answer({}, 404) : answer(daemon.step);
      if (url.pathname.endsWith("/paste")) return answer({});
      if (daemon.gate !== null) await daemon.gate;
      if (daemon.no !== null) return answer({ detail: daemon.no.detail, ...(daemon.no.term ? { term: daemon.no.term } : {}) }, daemon.no.status);
      if (url.pathname.endsWith("/go-back")) daemon.step = mkStep({ request: String(json?.request), turn_id: String(json?.turn_id) });
      else if (url.pathname.endsWith("/return")) daemon.step = mkStep({ act: "return", request: String(json?.request), from_session_id: "s-copy", session_id: "s-first" });
      else return answer({ id: "t-new" });
      return answer(daemon.step);
    }),
  );
}

const TEXT = "Make the title blue\nand the text\n\n  wider";
const TURN = mkTurn(7, { items: [{ item: "Prose", text: TEXT }] });

function Asks({ turn }: { turn: Turn }): ReactElement {
  const ask = useContext(FromHereContext);
  const menu = useContext(WaysMenuContext);
  return (
    <>
      {ask === null ? null : <button type="button" data-testid="ask" onClick={() => ask(turn)} />}
      {menu === null ? null : <button type="button" data-testid="list" onClick={menu.openList} />}
      {menu?.toEarlier ? <button type="button" data-testid="switch" onClick={menu.toEarlier} /> : null}
    </>
  );
}
const Where = (): ReactElement => <output data-testid="where">{useLocation().pathname}</output>;

interface Opts {
  harness?: string;
  row?: Partial<TermRow>;
  presumed?: boolean;
  sid?: string;
}
let qc: QueryClient;
const ui = (o: Opts = {}): ReactElement => {
  const harness = o.harness ?? "claude";
  const row = mkTermRow({ harness, ...o.row });
  return (
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/terminals/t1"]}>
        <Where />
        <WaysHost termId="t1" harness={harness} row={row} sid={o.sid ?? "s-first"} presumed={o.presumed ?? false} name="Reader fonts">
          <Asks turn={TURN} />
          <WayStartLine term={row} place="foot" />
        </WaysHost>
      </MemoryRouter>
    </QueryClientProvider>
  );
};
const id = (t: string): HTMLElement => screen.getByTestId(t);
const press = (t: string): void => void fireEvent.click(id(t));
async function openSheet(o: Opts = {}): Promise<void> {
  render(ui(o));
  press("ask");
  await waitFor(() => expect(id("from-here-way-second").textContent).not.toBe("One moment."));
}

let endPlace: (() => void) | null = null;
const prompt = (part: Partial<QuotePlace>): void => {
  endPlace = tellQuotePlace("t1", part);
};

beforeEach(() => {
  qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  Object.assign(daemon, { calls: [], plan: mkPlan({ n: 12, after: 3 }), step: null, no: null, gate: null });
  Object.assign(fake, { rows: [], turns: [], loadedFrom: 0, gen: "g" });
  fake.loadOlder.mockClear();
  window.localStorage.clear();
  resetPressedForTest();
  __resetToasts();
  stubScreen(false);
  rig();
});
afterEach(() => {
  cleanup();
  endPlace?.();
  endPlace = null;
  qc.clear();
  vi.unstubAllGlobals();
});

/** The parts of the sheet in order: what a person sees keep its place. */
const shape = (): string[] =>
  Array.from(id("from-here-sheet").querySelectorAll<HTMLElement>("[data-testid]"))
    .map((e) => e.dataset.testid ?? "")
    .filter((t) => !t.endsWith("-open"));

describe.each([false, true])("the sheet of a message (phone=%s)", (phone) => {
  beforeEach(() => stubScreen(phone));

  describe.each(["claude", "omp"])("%s", (harness) => {
    it("says what each of the two does, and counts the person's messages with the chosen one", async () => {
      await openSheet({ harness });
      expect(id("from-here-quote").textContent).toBe('"Make the title blue"');
      expect(id("from-here-way").textContent).toContain("Opens a new terminal that starts just before this message.");
      expect(id("from-here-way-second").textContent).toBe("This one stays as it is.");
      expect(id("from-here-back-second").textContent).toBe("This message and your 3 after it stay in the earlier way.");
      expect(id("from-here-files").textContent).toBe("Files stay as they are now. Both ways use the same files.");
      const more = id("from-here-more").textContent ?? "";
      expect(more.includes("/rewind")).toBe(harness === "claude");
      expect(more.includes("omp cannot put files back.")).toBe(harness === "omp");
    });

    it.each(Object.keys(REASONS) as TermWayWhy[])("greyed for %s it keeps its shape, says that one reason and does nothing", async (why) => {
      await openSheet({ harness });
      const before = shape();
      cleanup();
      qc.clear();
      daemon.plan = mkPlan({ n: 12, after: 3, no_back: mkNo(why) });
      await openSheet({ harness });
      expect(shape()).toEqual(before);
      expect(id("from-here-back-second").textContent).toBe(REASONS[why]);
      expect(id("from-here-back-go").getAttribute("aria-disabled")).toBe("true");
      expect(id("from-here-sheet").textContent?.split(REASONS[why])).toHaveLength(2);
      press("from-here-back-go");
      expect(posts("/t1/go-back")).toEqual([]);
      expect(id("from-here-way-go").getAttribute("aria-disabled")).toBeNull();
    });
  });

  it("a double press sends one request, and a second try after a failure sends the same id", async () => {
    let open: () => void = () => undefined;
    daemon.gate = new Promise((r) => (open = r));
    daemon.no = { status: 503, detail: "The terminals do not answer now." };
    await openSheet();
    press("from-here-back-go");
    press("from-here-back-go");
    press("from-here-way-go");
    await act(async () => open());
    await waitFor(() => expect(id("from-here-back-second").textContent).toBe("The terminals do not answer now."));
    expect(posts("/t1/go-back")).toHaveLength(1);
    expect(posts("")).toHaveLength(0);

    daemon.no = null;
    press("from-here-back-go");
    await waitFor(() => expect(screen.queryByTestId("from-here-sheet")).toBeNull());
    const [first, second] = posts("/t1/go-back");
    expect(first).toEqual({ session_id: "s-first", turn_id: TURN.id, request: expect.stringMatching(/^[0-9a-f]{32}$/) });
    expect(second?.request).toBe(first?.request);
  });

  it("another way opens its own terminal, at the message, and this one is not touched", async () => {
    await openSheet();
    press("from-here-way-go");
    await waitFor(() => expect(id("where").textContent).toBe("/terminals/t-new"));
    expect(posts("")).toEqual([expect.objectContaining({ harness: "claude", cwd: "/synthetic/alpha", way_from: { session_id: "s-first", turn_id: TURN.id, request: expect.any(String) } })]);
    expect(posts("/t1/go-back")).toEqual([]);
  });
});

it("the other terminal that has the way open is one press away", async () => {
  daemon.plan = mkPlan({ no_back: mkNo("open-elsewhere", "t-9") });
  await openSheet();
  expect(id("from-here-back-open").getAttribute("href")).toContain("t-9");
});

it("the list has the end of the conversation and the last five, then older ones", async () => {
  fake.turns = Array.from({ length: 16 }, (_, n) => mkTurn(n, { role: n % 2 === 0 ? "human" : "assistant", items: [{ item: "Prose", text: `words ${n}` }] }));
  render(ui());
  press("list");
  expect(screen.getByText(FROM_EARLIER)).toBeTruthy();
  expect(id("from-here-now").textContent).toBe("Now, the end of the conversation");
  const picks = (): string[] => screen.getAllByTestId("from-here-pick").map((p) => p.textContent ?? "");
  expect(picks()).toEqual([14, 12, 10, 8, 6].map((n) => `"words ${n}"`));
  press("from-here-older");
  expect(picks()).toHaveLength(8);
  expect(screen.queryByTestId("from-here-older")).toBeNull();
  fireEvent.click(screen.getAllByTestId("from-here-pick")[1]);
  await waitFor(() => expect(id("from-here-quote").textContent).toBe('"words 12"'));
});

it("a conversation kb has not saved yet is said to be that, not one without messages", () => {
  const { unmount } = render(ui());
  press("list");
  expect(screen.queryByTestId("from-here-unsaved")).toBeNull();
  unmount();
  fake.gen = "";
  render(ui());
  press("list");
  expect(id("from-here-unsaved").textContent).toBe("kb has not saved the messages of this conversation yet.");
});

it("from the end of the conversation there is only another way", async () => {
  render(ui());
  press("list");
  press("from-here-now");
  await waitFor(() => expect(id("from-here-way-go").getAttribute("aria-disabled")).toBeNull());
  expect(screen.queryByTestId("from-here-back")).toBeNull();
  press("from-here-way-go");
  await waitFor(() => expect(posts("")).toHaveLength(1));
  expect(posts("")[0]?.way_from).toEqual({ session_id: "s-first", request: expect.any(String) });
});

it.each<[string, Opts]>([
  ["another tool", { harness: "codex" }],
  ["a guessed session", { presumed: true }],
  ["no session", { sid: "" }],
  ["an ended terminal", { row: { pane_dead: true } }],
  ["one that does not answer", { row: { stale: true } }],
])("is not drawn for %s", (_, o) => {
  render(ui(o));
  expect(screen.queryByTestId("ask")).toBeNull();
  expect(screen.queryByTestId("list")).toBeNull();
});

describe.each(["claude", "omp"])("after going back in %s", (harness) => {
  const line = (): HTMLElement => id("way-start");
  async function went(): Promise<void> {
    await openSheet({ harness });
    press("from-here-back-go");
    await waitFor(() => expect(line().textContent).toContain("You went back to before message 12."));
  }

  it("the text is on the prompt only after a press, whole, and is not sent", async () => {
    prompt({ rowHasText: () => false, brackets: () => true });
    await went();
    expect(posts("/t1/paste")).toEqual([]);
    fireEvent.click(within(line()).getByText(PUT));
    await waitFor(() => expect(posts("/t1/paste")).toEqual([{ text: TEXT }]));
  });

  it("Return works at once, and says why when there is text on the prompt", async () => {
    await went();
    daemon.no = { status: 409, detail: REASONS.text };
    fireEvent.click(within(line()).getByText(RETURN));
    await waitFor(() => expect(id("way-start-says").textContent).toBe(REASONS.text));
    expect(screen.getByTestId("way-start-return")).toBeTruthy();

    daemon.no = null;
    press("way-start-return");
    await waitFor(() => expect(screen.queryByTestId("way-start")).toBeNull());
    const [first, second] = posts("/t1/return");
    expect(first).toEqual({ session_id: "s-first", request: expect.any(String) });
    expect(second).toEqual(first);
  });

  it("the earlier way open elsewhere: that terminal is one press away", async () => {
    await went();
    daemon.no = { status: 409, detail: REASONS["open-elsewhere"], term: "t-9" };
    press("way-start-return");
    await waitFor(() => expect(id("way-start-open").getAttribute("href")).toContain("t-9"));
  });

  it("the line ends with the first message; the earlier way is in More then", async () => {
    const origin = mkWay({ kind: "back", harness, left_at: { n: 12 } });
    render(ui({ harness }));
    press("ask");
    await waitFor(() => expect(id("from-here-back-go").getAttribute("aria-disabled")).toBeNull());
    press("from-here-back-go");
    await waitFor(() => expect(line()).toBeTruthy());
    expect(screen.queryByTestId("switch")).toBeNull();
    cleanup();

    fake.rows = [{ term: "t1", session_id: "s-copy", state: "working" }];
    render(ui({ harness, sid: "s-copy", row: { origin } }));
    await waitFor(() => expect(screen.queryByTestId("way-start")).toBeNull());
    press("switch");
    await waitFor(() => expect(posts("/t1/return")).toEqual([{ session_id: "s-first", request: expect.any(String) }]));
  });
});

it("Switch to the earlier way says why it does not", async () => {
  daemon.step = mkStep({ fresh: false });
  daemon.no = { status: 409, detail: REASONS.works };
  render(ui({ sid: "s-copy", row: { origin: mkWay({ kind: "back" }) } }));
  press("switch");
  await waitFor(() => expect(peekToasts().map((t) => t.msg)).toEqual([REASONS.works]));
});

it("nothing of a message is kept in the store of the browser", async () => {
  await openSheet();
  press("from-here-back-go");
  await waitFor(() => expect(id("way-start")).toBeTruthy());
  expect(window.localStorage.getItem("kb:term.ways-pressed")).toContain(TURN.id);
  expect(JSON.stringify({ ...window.localStorage })).not.toContain("title blue");
});

it("on a device that only looks it is said once: by the conversation where that is open, else above the prompt", async () => {
  daemon.step = mkStep({ turn_id: TURN.id });
  const origin = mkWay({ kind: "back", left_at: { n: 12 } });
  function Says(): null {
    const saysIt = useContext(WaysHereContext)?.saysIt;
    useEffect(() => saysIt?.(), [saysIt]);
    return null;
  }
  const row = mkTermRow({ origin });
  const page = (open: boolean): ReactElement => (
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <WaysHost termId="t1" harness="claude" row={row} sid="s-copy" presumed={false}>
          {open ? <Says /> : null}
          <WayStartLine term={row} place="foot" />
        </WaysHost>
      </MemoryRouter>
    </QueryClientProvider>
  );
  const { rerender } = render(page(false));
  await waitFor(() => expect(id("way-start-says").textContent).toBe("You went back to before message 12."));
  rerender(page(true));
  await waitFor(() => expect(screen.queryByTestId("way-start")).toBeNull());
  rerender(page(false));
  await waitFor(() => expect(id("way-start")).toBeTruthy());
});
