// @vitest-environment jsdom
// WAYS-SEEN - the lines of the other ways in the real Conversation view. The data hooks are faked; which line stands
// where is pinned in lib/sessionWays.test.ts, what each says in components/sessions/ways.dom.test.tsx.
import { cleanup, fireEvent, render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactElement } from "react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WayPoint } from "../../api/generated/WayPoint";
import type { ConvTurnsValue } from "./mergeTurns";

const fake = vi.hoisted(() => ({ value: null as unknown }));

vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("../../hooks/useArtifactHost", async (o) => ({ ...(await o<typeof import("../../hooks/useArtifactHost")>()), useIdentity: () => null }));
vi.mock("../../hooks/useConvTail", () => ({ useConvTail: () => ({ state: "off", result: undefined }) }));
vi.mock("../../hooks/useConvTurns", () => ({
  useConvTurns: () => ({
    value: fake.value,
    query: { isError: false, isPending: false, refetch: vi.fn() },
    turnsByOrdinal: new Map(),
    total: (fake.value as ConvTurnsValue).total,
    loadedFrom: 0,
    visibleCount: 4,
    loadOlder: vi.fn(async () => undefined),
    loadThrough: vi.fn(async () => undefined),
    loadAll: vi.fn(async () => undefined),
  }),
}));
vi.mock("../../hooks/useDispatch", () => ({ useDispatchEnabled: () => false }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useSessionRefs", () => ({ useSessionFiles: () => ({ data: [] }), useSessionCommits: () => ({ data: [] }) }));

import { mkWay } from "../../lib/sessionWays.testutil";
import { mkTurn } from "./convTurnsFixture.testutil";
import { clearConvPlaces, ConvView } from "./ConvView";

const id = (n: number): string => mkTurn(n).id;
const turn = (n: number) => mkTurn(n, { role: n % 2 === 0 ? "human" : "assistant", items: [{ item: "Prose", text: `synthetic words ${n}` }] });
const held = (ways: WayPoint[]): ConvTurnsValue => ({
  total: 4,
  captureGen: "1000-4",
  windows: [{ from: 0, to: 3, turns: [0, 1, 2, 3].map(turn) }],
  ...(ways.length > 0 ? { ways } : {}),
});
const child = (n: number, session_id: string): WayPoint => ({ turn_id: id(n), origin: false, way: mkWay({ session_id, title: `Way ${session_id}` }) });

const qc = new QueryClient();
const view = (phone: boolean): ReactElement => (
  <QueryClientProvider client={qc}>
    <MemoryRouter>
      <ConvView
        sid="sid-1"
        presumed={false}
        harness="claude"
        termId="t1"
        termFontPx={14}
        stripRows={8}
        onStripRows={() => undefined}
        onClose={() => undefined}
        height={400}
        cellPx={17}
        maxStripRows={20}
        onFocusTerm={() => undefined}
        {...(phone ? { phone: true } : {})}
      />
    </MemoryRouter>
  </QueryClientProvider>
);
const after = (a: Element, b: Element): boolean => (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
const turnEl = (c: HTMLElement, n: number): Element => c.querySelector(`[data-turn="${id(n)}"]`) as Element;

beforeEach(() => clearConvPlaces());
afterEach(cleanup);

describe.each([false, true])("another way in a conversation (phone=%s)", (phone) => {
  it("there is no line where there is no other way", () => {
    fake.value = held([]);
    const { queryByTestId } = render(view(phone));
    expect(queryByTestId("convview-ways")).toBeNull();
  });

  it("the earlier one says where the other starts, between the two turns", () => {
    fake.value = held([child(1, "s-2")]);
    const { container, getByTestId } = render(view(phone));
    const line = getByTestId("convview-ways");
    expect(line.textContent).toContain('Another way starts here: "Way s-2"');
    expect(after(turnEl(container, 1), line) && after(line, turnEl(container, 2))).toBe(true);
    expect(getByTestId("convview-way-open").getAttribute("href")).toBe("/sessions/s-2");
  });

  it("the new one says how far the two are the same", () => {
    fake.value = held([{ turn_id: id(1), origin: true, way: mkWay() }]);
    const { getByTestId } = render(view(phone));
    expect(getByTestId("convview-ways").textContent).toContain('Up to here it is the same as "Reader fonts"');
  });

  it("after a step back the earlier one ends with where the terminal went on", () => {
    fake.value = held([{ origin: false, way: mkWay({ kind: "back" }) }]);
    const { container, getByTestId } = render(view(phone));
    const line = getByTestId("convview-ways");
    expect(line.textContent).toContain("The terminal went on from before message 12.");
    expect(after(turnEl(container, 3), line)).toBe(true);
  });

  it("three from one place are one line, and Show lists them there", () => {
    fake.value = held([child(1, "a"), child(1, "b"), child(1, "c")]);
    const { getByTestId, queryAllByTestId } = render(view(phone));
    expect(queryAllByTestId("convview-way")).toHaveLength(0);
    expect(getByTestId("convview-ways").textContent).toContain("3 other ways start here");
    fireEvent.click(getByTestId("convview-ways-show"));
    expect(queryAllByTestId("convview-way")).toHaveLength(3);
    fireEvent.click(getByTestId("convview-ways-show"));
    expect(queryAllByTestId("convview-way")).toHaveLength(0);
  });

  it("a line that comes later draws no turn anew", () => {
    fake.value = held([]);
    const { container, rerender, getByTestId } = render(view(phone));
    const before = turnEl(container, 3);
    fake.value = { ...(fake.value as ConvTurnsValue), ways: [child(1, "s-2")] };
    rerender(view(phone));
    expect(getByTestId("convview-ways")).toBeTruthy();
    expect(turnEl(container, 3)).toBe(before);
  });
});
