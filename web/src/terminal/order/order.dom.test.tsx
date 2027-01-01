// @vitest-environment jsdom
//
// Moving the rows of the lists of terminals, on the page and in the column, against a fake daemon that
// keeps the order as the real one does.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, createEvent, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { ReactElement } from "react";
import type { TermOrderMove } from "../../api/generated/TermOrderMove";
import type { TermRow } from "../../api/terms";

vi.mock("../../components/ConfirmProvider", () => ({ useConfirm: () => vi.fn(), useConfirmOptional: () => null }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../peek", () => ({ usePeekTrigger: () => ({ onFocus() {} }) }));
vi.mock("../ticketStash", () => ({ premintTicket: vi.fn() }));
vi.mock("../enginePool", async () => ({ ...(await import("../hub/openTestKit")), prepareTerminal: vi.fn() }));
vi.mock("../useOpenTerminals", () => import("../hub/openTestKit"));
vi.mock("../starts/useTermStarts", () => ({ useTermStarts: vi.fn() }));

import { __resetToasts, peekToasts } from "../../lib/toast";
import { resetPlacesForTest } from "../groups/heldPlaces";
import { HubGroupSection } from "../hub/HubGroupSection";
import { HubSwitcher } from "../hub/HubSwitcher";
import { groupHub } from "../hub/hubGroups";
import { resetOpen } from "../hub/openTestKit";
import { mkTerm } from "../hub/switchTestKit";
import { useSwitchRows } from "../hub/useSwitchRows";
import { resetSeatsForTest } from "./openSeats";
import { afterMove } from "./ownOrder";

const TITLES: Record<string, string> = { a: "Alpha work", b: "Beta work", c: "Gamma work" };
let rows: TermRow[];
let asked: { path: string; body: Record<string, unknown> }[];
let refuse: boolean;
/** Set: the next answer to a move waits for it. */
let hold: Promise<void> | null;

const row = (id: string, n: number): TermRow =>
  mkTerm(id, {
    cwd: "/w/proj",
    label: TITLES[id],
    pinned: false,
    started_unix: n * 100,
    order_id: n,
    order_since_unix: n * 100,
    order_fixed: false,
  });

const json = (status: number, b: unknown): Response =>
  new Response(JSON.stringify(b), { status, headers: { "Content-Type": "application/json" } });

async function answer(method: string, path: string, body: Record<string, unknown>): Promise<Response> {
  if (method === "GET" && path === "/api/terms") return json(200, { terms: rows });
  if (!path.startsWith("/api/terms/order")) return json(path === "/api/groups" ? 404 : 200, {});
  asked.push({ path, body });
  if (hold !== null) await hold;
  if (refuse) return json(500, { title: "Internal Server Error", detail: "the order could not be read or written" });
  if (path.endsWith("/automatic")) {
    rows = rows.map((r) => {
      const next: TermRow = { ...r, order_fixed: false };
      delete next.order_at;
      return next;
    });
  } else rows = afterMove(rows, body as unknown as TermOrderMove);
  return json(200, { rev: 1 });
}

function Page({ phone }: { phone: boolean }) {
  return (
    <>
      {groupHub(useSwitchRows()).map((g) => (
        <HubGroupSection key={g.key} group={g} now={0} phone={phone} onBusy={() => {}} onNew={() => {}} />
      ))}
    </>
  );
}

const noop = (): void => undefined;
/** `first`: the order before anything is moved. The page has the newest first, the column the oldest. */
const PLACES = {
  page: { ui: <Page phone={false} />, row: '[data-testid="hub-row"]', first: ["c", "b", "a"] },
  column: { ui: <HubSwitcher currentId="b" />, row: "[data-switch-row]", first: ["a", "b", "c"] },
  "small column": { ui: <HubSwitcher currentId="b" full={false} />, row: "[data-switch-row]", first: ["a", "b", "c"] },
} as const;

async function mount(ui: ReactElement, sel: string): Promise<QueryClient> {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/terminals/b"]}>{ui}</MemoryRouter>
    </QueryClientProvider>,
  );
  await waitFor(() => expect(document.querySelectorAll(sel)).toHaveLength(3));
  return qc;
}

const order = (sel: string): string[] => [...document.querySelectorAll<HTMLElement>(sel)].map((e) => e.dataset.term ?? "");
const at = (sel: string, id: string): HTMLElement => document.querySelector<HTMLElement>(`${sel}[data-term="${id}"]`) as HTMLElement;
const UP = { key: "ArrowUp", ctrlKey: true, shiftKey: true };

/** A drag event with a `dataTransfer`, which jsdom has none of; `clientY` is above or below the middle of a row. */
function drag(type: "dragStart" | "dragOver" | "drop", el: Element, clientY = 0): Event {
  const e = createEvent[type](el, { bubbles: true, cancelable: true });
  Object.defineProperty(e, "dataTransfer", { value: { setData: noop, types: [], dropEffect: "none" } });
  Object.defineProperty(e, "clientY", { value: clientY });
  fireEvent(el, e);
  return e;
}

beforeAll(() => {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      this.open = true;
    };
  }
});
beforeEach(() => {
  localStorage.clear();
  __resetToasts();
  resetPlacesForTest();
  resetSeatsForTest();
  resetOpen();
  rows = [row("a", 1), row("b", 2), row("c", 3)];
  asked = [];
  refuse = false;
  hold = null;
  vi.stubGlobal("matchMedia", (q: string) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) =>
      answer(init?.method ?? "GET", new URL(String(input), "http://x").pathname, init?.body ? JSON.parse(String(init.body)) : {}),
    ),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

for (const [name, { ui, row: sel, first }] of Object.entries(PLACES)) {
  const [x, y, z] = first;
  describe(`the ${name}`, () => {
    it("moves the focused row with the keyboard, keeps the focus on it and says where it went", async () => {
      await mount(ui, sel);
      expect(order(sel)).toEqual([x, y, z]);
      act(() => at(sel, z).focus());
      expect(at(sel, z).getAttribute("aria-keyshortcuts")).toContain("Control+Shift+ArrowUp");
      fireEvent.keyDown(at(sel, z), UP);
      await waitFor(() => expect(order(sel)).toEqual([x, z, y]));
      await waitFor(() => expect(screen.getByTestId("order-say").textContent).toBe(`${TITLES[z]} moved. It is number 2 of 3.`));
      expect((document.activeElement as HTMLElement).dataset.term).toBe(z);
      expect(asked[0].body).toMatchObject({ term: z, after: x });
    });

    it("drops a dragged row where the line is", async () => {
      await mount(ui, sel);
      fireEvent.pointerDown(at(sel, x), { pointerType: "mouse" });
      drag("dragStart", at(sel, x));
      // jsdom draws nothing: every box is at 0 and 0 high, so this is the lower half.
      const over = drag("dragOver", at(sel, z), 1);
      expect(over.defaultPrevented).toBe(true);
      expect(document.querySelectorAll("[data-order-drop]")).toHaveLength(1);
      expect(drag("drop", at(sel, z), 1).defaultPrevented).toBe(true);
      expect(document.querySelector("[data-order-drop]")).toBeNull();
      await waitFor(() => expect(order(sel)).toEqual([y, z, x]));
    });

    it("a finger takes hold of no row", async () => {
      await mount(ui, sel);
      fireEvent.pointerDown(at(sel, x), { pointerType: "touch" });
      expect(drag("dragStart", at(sel, x)).defaultPrevented).toBe(true);
      expect(drag("dragOver", at(sel, z), 1).defaultPrevented).toBe(false);
      drag("drop", at(sel, z), 1);
      expect(asked).toEqual([]);
    });

    it("the keys do nothing at the end of the list, and nothing with an older daemon", async () => {
      rows = rows.map((r) => ({ ...r, order_fixed: r.id === x ? false : undefined }));
      await mount(ui, sel);
      fireEvent.keyDown(at(sel, x), UP);
      fireEvent.keyDown(at(sel, z), UP);
      expect(asked).toEqual([]);
      expect(at(sel, z).hasAttribute("aria-keyshortcuts")).toBe(false);
    });
  });
}

describe("what the daemon says", () => {
  const { ui, row: sel } = PLACES.column;

  it("puts the row back when it is refused, and says so", async () => {
    await mount(ui, sel);
    refuse = true;
    fireEvent.keyDown(at(sel, "c"), UP);
    await waitFor(() => expect(peekToasts().slice(-1)[0]?.msg).toMatch(/^Not moved: /));
    await waitFor(() => expect(order(sel)).toEqual(["a", "b", "c"]));
  });

  it("a list that was read before the answer does not take the row back", async () => {
    const qc = await mount(ui, sel);
    let go = noop;
    hold = new Promise<void>((r) => (go = r));
    fireEvent.keyDown(at(sel, "c"), UP);
    await waitFor(() => expect(order(sel)).toEqual(["a", "c", "b"]));
    await act(() => qc.invalidateQueries({ queryKey: ["terms"] }));
    expect(order(sel)).toEqual(["a", "c", "b"]);
    go();
    await waitFor(() => expect(rows.every((r) => r.order_fixed)).toBe(true));
    expect(order(sel)).toEqual(["a", "c", "b"]);
  });

  it("the automatic order comes back from the head of the list, and the menu is there only until then", async () => {
    await mount(ui, sel);
    expect(screen.queryByTestId("order-menu")).toBeNull();
    fireEvent.keyDown(at(sel, "c"), UP);
    fireEvent.click(await screen.findByTestId("order-menu"));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Use the automatic order" }));
    await waitFor(() => expect(order(sel)).toEqual(["a", "b", "c"]));
    expect(asked[1]).toEqual({ path: "/api/terms/order/automatic", body: { blocks: ["project:proj"] } });
    await waitFor(() => expect(screen.queryByTestId("order-menu")).toBeNull());
  });
});

describe("the menu of a row on the page", () => {
  const sel = PLACES.page.row;
  const menu = (id: string): HTMLElement => {
    const item = screen.getAllByTestId("hub-item").find((x) => x.dataset.term === id) as HTMLElement;
    return within(item).getByTestId("hub-actions-menu");
  };

  it("has Move up and Move down, each only where there is room", async () => {
    await mount(PLACES.page.ui, sel);
    fireEvent.click(menu("c"));
    expect((screen.getByRole("menuitem", { name: "Move up" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole("menuitem", { name: "Move down" }));
    await waitFor(() => expect(order(sel)).toEqual(["b", "c", "a"]));
  });

  it("has them on a phone too", async () => {
    vi.stubGlobal("matchMedia", (q: string) => ({ matches: true, media: q, addEventListener() {}, removeEventListener() {} }));
    await mount(<Page phone />, sel);
    fireEvent.click(menu("a"));
    const sheet = await screen.findByTestId("hub-row-sheet");
    expect((within(sheet).getByTestId("hub-act-down") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(within(sheet).getByTestId("hub-act-up"));
    await waitFor(() => expect(order(sel)).toEqual(["c", "a", "b"]));
  });

  it("a pin goes to the top of a list that stands still", async () => {
    rows = afterMove(rows, { term: "a", before: "c", rows: ["c", "b", "a"].map((term) => ({ term, block: "project:proj" })) });
    await mount(PLACES.page.ui, sel);
    expect(order(sel)).toEqual(["a", "c", "b"]);
    fireEvent.click(screen.getByRole("button", { name: "Pin Beta work" }));
    await waitFor(() => expect(order(sel)).toEqual(["b", "a", "c"]));
  });

  it("is without them when the daemon keeps no order", async () => {
    rows = rows.map((r) => ({ ...r, order_fixed: undefined }));
    await mount(PLACES.page.ui, sel);
    fireEvent.click(menu("b"));
    expect(screen.getByRole("menuitem", { name: "Rename" })).toBeTruthy();
    expect(screen.queryByRole("menuitem", { name: "Move up" })).toBeNull();
  });
});
