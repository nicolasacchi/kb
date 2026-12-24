// @vitest-environment jsdom
// "Save to kb" - where the action is: on a finished answer and nowhere else, and what a press hands to the sheet. The
// real ConvView and list are mounted; the data hooks and the sheet are faked. Everything here is synthetic.

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { TailResult, TailTurnWire } from "../../../api/convTail";
import type * as ConvFind from "../../../hooks/useConvFind";

const fake = vi.hoisted(() => ({
  tail: { state: "off", result: undefined } as { state: "ok" | "off"; result: unknown },
  sheet: vi.fn(),
}));

vi.mock("./SaveAnswerSheet", () => ({
  SaveAnswerSheet: (p: unknown) => {
    fake.sheet(p);
    return null;
  },
}));
vi.mock("../useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("../../../hooks/useConvTail", () => ({ useConvTail: () => fake.tail }));
vi.mock("../../../hooks/useConvSubagents", () => ({ useConvSubagents: () => ({ cards: [], reader: undefined }) }));
vi.mock("../../../hooks/useConvTurns", () => {
  const turn = (n: number, role: string, items: unknown[]) => ({
    id: `t-${n}`,
    ordinal: n,
    role,
    ts: "2026-05-01T12:00:00Z",
    sidechain: false,
    agent_id: null,
    raw_lines: [n],
    items,
  });
  const prose = (text: string) => ({ item: "Prose", text });
  const thought = { item: "Thinking", empty: false, len: 3, text: "hmm" };
  const value = {
    total: 3,
    captureGen: "1000-3",
    windows: [
      {
        from: 1,
        to: 3,
        turns: [
          turn(1, "human", [prose("synthetic question")]),
          turn(2, "assistant", [thought]),
          turn(3, "assistant", [prose("first part"), thought, prose("second part")]),
        ],
      },
    ],
  };
  return {
    useConvTurns: () => ({
      value,
      query: { isError: false, isPending: false, refetch: vi.fn() },
      turnsByOrdinal: new Map(),
      total: 3,
      loadedFrom: 1,
      visibleCount: 3,
      loadOlder: vi.fn(async () => undefined),
      loadThrough: vi.fn(async () => undefined),
      loadAll: vi.fn(async () => undefined),
    }),
  };
});
vi.mock("../../../hooks/useDispatch", () => ({ useDispatchEnabled: () => false }));
vi.mock("../../../hooks/useLiveSessions", () => ({
  useLiveSessions: () => ({
    rows: [{ session_id: "sid-1", holder: "human", state: "waiting", blocked: false, since_unix: 1_000, name: "Compare the caches", project: "widgets" }],
    loading: false,
  }),
}));
vi.mock("../../../hooks/useSessionRefs", () => ({ useSessionFiles: () => ({ data: [] }), useSessionCommits: () => ({ data: [] }) }));
vi.mock("../../../hooks/useConvFind", async (orig) => ({
  ...(await orig<typeof ConvFind>()),
  useConvFind: () => ({ status: "ok", q: "", result: { kind: "ok", find: { q: "", scope: "all", total_matches: 0, truncated: false, matches: [] } } }),
}));

import { ConvView } from "../ConvView";

const wire = (n: number, text: string, over: Partial<TailTurnWire>): TailTurnWire =>
  ({
    id: `t-${n}`,
    ordinal: 0,
    role: "assistant",
    ts: null,
    sidechain: false,
    agent_id: null,
    raw_lines: [],
    items: [{ item: "Prose", text }],
    provisional: false,
    stable: true,
    ...over,
  }) as TailTurnWire;

function tail(turns: TailTurnWire[]): void {
  const result: TailResult = {
    available: true,
    sessionId: "sid-1",
    turns,
    captureNewestTurnId: null,
    nextFrom: 0,
    size: 0,
    gap: false,
    asOfUnix: 1_000,
    requestedAfter: "t-3",
  };
  fake.tail = { state: "ok", result };
}

function view(phone: boolean): void {
  render(
    <ConvView
      sid="sid-1"
      presumed={false}
      harness="claude"
      termId="t1"
      termFontPx={14}
      onClose={() => undefined}
      height={400}
      onFocusTerm={() => undefined}
      phone={phone}
    />,
  );
}

/** The turns that offer "Save to kb". */
const offered = (): Array<string | undefined> =>
  screen.queryAllByTestId("convview-save-answer").map((b) => b.closest<HTMLElement>("[data-turn]")?.dataset.turn);

afterEach(() => {
  cleanup();
  fake.sheet.mockClear();
  fake.tail = { state: "off", result: undefined };
});

describe.each([false, true])("Save to kb (phone: %s)", (phone) => {
  it("is on a written answer, not on a prompt or a turn without one, and hands over its text, turn and session", () => {
    view(phone);
    expect(offered()).toEqual(["t-3"]);
    expect(fake.sheet).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Save to kb" }));
    expect(fake.sheet.mock.lastCall![0]).toMatchObject({
      answer: { text: "first part\n\nsecond part", turnId: "t-3", ts: "2026-05-01T12:00:00Z" },
      sid: "sid-1",
      liveName: "Compare the caches",
      liveProject: "widgets",
      phone,
    });
  });

  it("is not on the answer that is still being written", () => {
    tail([wire(4, "finished", {}), wire(5, "half of", { provisional: true })]);
    view(phone);
    expect(screen.getAllByTestId("convview-copy-answer")).toHaveLength(4);
    expect(offered()).toEqual(["t-3", "t-4"]);
  });

  it("a turn with no lasting id is handed over without one", () => {
    tail([wire(4, "finished", { stable: false })]);
    view(phone);
    const saves = screen.getAllByTestId("convview-save-answer");
    fireEvent.click(saves[saves.length - 1]);
    expect(fake.sheet.mock.lastCall![0]).toMatchObject({ answer: { text: "finished", turnId: null, ts: null } });
  });
});
