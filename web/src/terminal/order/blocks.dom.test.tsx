// @vitest-environment jsdom
//
// Moving whole projects and named groups, on the page and in the column, against a fake daemon that keeps their order
// as the real one does.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, createEvent, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { useRef, type ReactElement } from "react";
import type { TermOrderBlockMove } from "../../api/generated/TermOrderBlockMove";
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
import { useGroups } from "../groups/useGroups";
import { HubGroupSection } from "../hub/HubGroupSection";
import { HubSwitcher } from "../hub/HubSwitcher";
import { groupHub } from "../hub/hubGroups";
import { resetOpen } from "../hub/openTestKit";
import { mkTerm } from "../hub/switchTestKit";
import { useSwitchRows } from "../hub/useSwitchRows";
import { afterBlockMove } from "./blockOrder";
import { resetSeatsForTest } from "./openSeats";
import { BlockOrderContext, useBlockOrder } from "./useBlockOrder";

const GROUP = "g-0123456789abcdef";
let rows: TermRow[];
let asked: { path: string; body: Record<string, unknown> }[];
let refuse: boolean;
/** How long the daemon takes to answer a move. */
let slow = 0;

const row = (id: string, project: string, n: number, o: Partial<TermRow> = {}): TermRow => ({
  ...mkTerm(id, { cwd: `/w/${project}`, label: `Work ${id}`, pinned: false, started_unix: 500, order_id: n, order_since_unix: 500, order_fixed: false }),
  ...o,
});

const json = (status: number, b: unknown): Response =>
  new Response(JSON.stringify(b), { status, headers: { "Content-Type": "application/json" } });

function answer(method: string, path: string, body: Record<string, unknown>): Response {
  if (method === "GET" && path === "/api/terms") return json(200, { terms: rows });
  if (method === "GET" && path === "/api/groups") return json(200, { rev: 1, groups: [{ id: GROUP, name: "Fonts", created_unix: 1, kept: true }] });
  if (!path.startsWith("/api/terms/order")) return json(200, {});
  asked.push({ path, body });
  if (refuse) return json(500, { title: "Internal Server Error", detail: "the order could not be read or written" });
  if (path.endsWith("/automatic")) {
    rows = rows.map((r) => {
      const next: TermRow = { ...r };
      delete next.order_block;
      return next;
    });
  } else rows = afterBlockMove(rows, body as unknown as TermOrderBlockMove);
  return json(200, { rev: 1 });
}

/** The part of the Terminals page that has the headings, wired as it is there. */
function Page({ phone = false }: { phone?: boolean }): ReactElement {
  const ref = useRef<HTMLDivElement | null>(null);
  const all = useSwitchRows();
  useGroups();
  const groups = groupHub(all);
  const shown = groups.map((g) => ({ key: g.key, name: g.project }));
  const { order, onKey, handlers } = useBlockOrder(ref, all, shown, () => shown.map((g) => g.key), true);
  return (
    <BlockOrderContext value={order}>
      <div ref={ref} onKeyDown={onKey} {...handlers}>
        {groups.map((g) => (
          <HubGroupSection key={g.key} group={g} now={0} phone={phone} onBusy={() => {}} onNew={() => {}} />
        ))}
      </div>
    </BlockOrderContext>
  );
}

const START = [`group:${GROUP}`, "project:alpha", "project:beta"];
const [G, A, B] = START;

async function mount(ui: ReactElement): Promise<void> {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/terminals/a"]}>{ui}</MemoryRouter>
    </QueryClientProvider>,
  );
  await waitFor(() => expect(blocks()).toHaveLength(rows.length));
}

const blocks = (): string[] => [...document.querySelectorAll<HTMLElement>("[data-block]")].map((e) => e.dataset.block ?? "");
const block = (key: string): HTMLElement => [...document.querySelectorAll<HTMLElement>("[data-block]")].find((e) => e.dataset.block === key) as HTMLElement;
const head = (key: string): HTMLElement => block(key).querySelector<HTMLElement>("[data-block-head]") as HTMLElement;
const grip = (key: string): HTMLElement => block(key).querySelector<HTMLElement>("[data-block-grip]") as HTMLElement;
const UP = { key: "ArrowUp", ctrlKey: true, shiftKey: true };

/** A drag event with a `dataTransfer`, which jsdom has none of; `clientY` is above or below the middle of a block. */
function drag(type: "dragStart" | "dragOver" | "drop", el: Element, clientY = 0): Event {
  const e = createEvent[type](el, { bubbles: true, cancelable: true });
  Object.defineProperty(e, "dataTransfer", { value: { setData: () => undefined, types: [], dropEffect: "none" } });
  Object.defineProperty(e, "clientY", { value: clientY });
  fireEvent(el, e);
  return e;
}

beforeEach(() => {
  localStorage.clear();
  __resetToasts();
  resetPlacesForTest();
  resetSeatsForTest();
  resetOpen();
  rows = [row("a", "alpha", 1), row("b", "beta", 2), row("f", "beta", 3, { group: GROUP, group_name: "Fonts" })];
  asked = [];
  refuse = false;
  slow = 0;
  vi.stubGlobal("matchMedia", (q: string) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const path = new URL(String(input), "http://x").pathname;
      if (slow > 0 && path.startsWith("/api/terms/order")) await new Promise((done) => setTimeout(done, slow));
      return answer(init?.method ?? "GET", path, init?.body ? JSON.parse(String(init.body)) : {});
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

for (const [name, ui] of Object.entries({ page: <Page />, column: <HubSwitcher currentId="a" /> })) {
  describe(`the ${name}`, () => {
    it("moves the project of the focused heading, keeps the focus on it and says where it went", async () => {
      await mount(ui);
      expect(blocks()).toEqual(START);
      act(() => head(B).focus());
      expect(document.activeElement).toBe(head(B));
      expect(head(B).getAttribute("aria-keyshortcuts")).toContain("Control+Shift+ArrowUp");
      fireEvent.keyDown(head(B), UP);
      await waitFor(() => expect(blocks()).toEqual([G, B, A]));
      await waitFor(() => expect(screen.getByTestId("order-say").textContent).toBe("beta moved. It is number 2 of 3."));
      expect(document.activeElement).toBe(head(B));
      expect(asked).toEqual([{ path: "/api/terms/order", body: { block: B, after: G, blocks: START } }]);
      // Before the group too.
      fireEvent.keyDown(head(B), UP);
      await waitFor(() => expect(blocks()).toEqual([B, G, A]));
      await waitFor(() => expect(asked).toHaveLength(2));
      fireEvent.keyDown(head(B), UP);
      expect(blocks()).toEqual([B, G, A]);
      expect(asked).toHaveLength(2);
    });

    it("drops a dragged project where the line is, also between two of them", async () => {
      await mount(ui);
      fireEvent.pointerDown(grip(G), { pointerType: "mouse" });
      drag("dragStart", grip(G));
      // jsdom draws nothing: every box is at 0 and 0 high, so this is the lower half.
      expect(drag("dragOver", head(B), 1).defaultPrevented).toBe(true);
      expect(block(B).dataset.orderDrop).toBe("after");
      const between = block(B).parentElement as HTMLElement;
      expect(drag("dragOver", between, 1).defaultPrevented).toBe(true);
      expect(document.querySelectorAll("[data-order-drop]")).toHaveLength(1);
      drag("drop", between, 1);
      expect(document.querySelector("[data-order-drop]")).toBeNull();
      await waitFor(() => expect(blocks()).toEqual([A, B, G]));
    });

    it("a finger takes hold of no heading, and a dragged row moves no project", async () => {
      await mount(ui);
      fireEvent.pointerDown(grip(B), { pointerType: "touch" });
      expect(drag("dragStart", grip(B)).defaultPrevented).toBe(true);
      expect(drag("dragOver", head(A), 0).defaultPrevented).toBe(false);
      drag("drop", head(A), 0);
      const link = block(B).querySelector("a[data-term]") as HTMLElement;
      fireEvent.pointerDown(link, { pointerType: "mouse" });
      drag("dragStart", link);
      expect(drag("dragOver", head(A), 0).defaultPrevented).toBe(false);
      drag("drop", head(A), 0);
      expect(asked).toEqual([]);
    });

    it("a drag whose end nobody heard is not gone on with by the next one", async () => {
      await mount(ui);
      const link = (key: string): HTMLElement => block(key).querySelector("a[data-term]") as HTMLElement;
      fireEvent.pointerDown(grip(G), { pointerType: "mouse" });
      drag("dragStart", grip(G));
      // Its heading went away in the middle, so there is no dragend. Then a row is dragged.
      drag("dragStart", link(B));
      expect(drag("dragOver", head(A), 1).defaultPrevented).toBe(false);
      drag("drop", head(A), 1);
      expect(asked).toEqual([]);
    });

    it("at the end of the list a key moves nothing and says so", async () => {
      await mount(ui);
      act(() => head(G).focus());
      fireEvent.keyDown(head(G), UP);
      await waitFor(() => expect(screen.getByTestId("order-say").textContent).toBe("Fonts is the first one already."));
      fireEvent.keyDown(head(B), { ...UP, key: "ArrowDown" });
      await waitFor(() => expect(screen.getByTestId("order-say").textContent).toBe("beta is the last one already."));
      expect(asked).toEqual([]);
    });

    it("cannot be moved with an older daemon, nor when it is the only one", async () => {
      rows = rows.map((r) => ({ ...r, order_fixed: undefined }));
      await mount(ui);
      fireEvent.keyDown(head(B), UP);
      expect(head(B).hasAttribute("tabindex")).toBe(false);
      cleanup();
      rows = [row("a", "alpha", 1)];
      await mount(ui);
      expect(head(A).hasAttribute("tabindex")).toBe(false);
      expect(grip(A).hasAttribute("draggable")).toBe(false);
      expect(asked).toEqual([]);
    });

    it("puts it back when it is refused, and says so", async () => {
      await mount(ui);
      refuse = true;
      slow = 150;
      act(() => head(B).focus());
      fireEvent.keyDown(head(B), UP);
      await waitFor(() => expect(blocks()).toEqual([G, B, A]));
      await waitFor(() => expect(peekToasts().slice(-1)[0]?.msg).toMatch(/^Not moved: /));
      await waitFor(() => expect(blocks()).toEqual(START));
      // Going back takes the heading out of the page for a moment too.
      await waitFor(() => expect(document.activeElement).toBe(head(B)));
    });
  });
}

it("the column does not scroll to the open terminal when a project is dropped far from it", async () => {
  const box = (top: number, height: number): DOMRect => ({ top, bottom: top + height, height, left: 0, right: 80, width: 80, x: 0, y: top, toJSON: () => ({}) });
  const rects = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    if (this.getAttribute("data-testid") === "hub-rail-marks") return box(0, 200);
    return this.getAttribute("data-term") === "a" ? box(900, 30) : box(0, 0);
  });
  try {
    await mount(<HubSwitcher currentId="a" />);
    const list = screen.getByTestId("hub-rail-marks");
    // The open one was brought into view as the column opened; then the list is where the pointer is.
    expect(list.scrollTop).toBeGreaterThan(0);
    list.scrollTop = 0;
    fireEvent.pointerDown(grip(G), { pointerType: "mouse" });
    drag("dragStart", grip(G));
    drag("dragOver", head(B), 1);
    drag("drop", head(B), 1);
    await waitFor(() => expect(blocks()).toEqual([A, B, G]));
    expect(list.scrollTop).toBe(0);
  } finally {
    rects.mockRestore();
  }
});

describe("the way back", () => {
  it("is one button at the head of the column, there only while the projects stand in his order", async () => {
    await mount(<HubSwitcher currentId="a" />);
    expect(screen.queryByTestId("order-blocks")).toBeNull();
    fireEvent.keyDown(head(B), UP);
    fireEvent.click(await screen.findByTestId("order-blocks"));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Back to order by name" }));
    await waitFor(() => expect(blocks()).toEqual(START));
    expect(asked[1]).toEqual({ path: "/api/terms/order/automatic", body: { blocks: [], by_name: true } });
    await waitFor(() => expect(screen.queryByTestId("order-blocks")).toBeNull());
  });
});

describe.each([
  ["on a computer", false],
  ["on a phone", true],
])("the menu of a heading %s", (_name, phone) => {
  it("moves a project and brings the order by name back", async () => {
    await mount(<Page phone={phone} />);
    const menu = (key: string): HTMLElement => within(block(key)).getByTestId("order-menu");
    fireEvent.click(menu(B));
    expect((screen.getByRole("menuitem", { name: "Move down" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.queryByRole("menuitem", { name: "Back to order by name" })).toBeNull();
    fireEvent.click(screen.getByRole("menuitem", { name: "Move up" }));
    await waitFor(() => expect(blocks()).toEqual([G, B, A]));
    fireEvent.click(menu(A));
    fireEvent.click(screen.getByRole("menuitem", { name: "Back to order by name" }));
    await waitFor(() => expect(blocks()).toEqual(START));
  });

  it("moves a named group", async () => {
    await mount(<Page phone={phone} />);
    fireEvent.click(await screen.findByTestId("group-menu"));
    expect((screen.getByRole("menuitem", { name: "Move up" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole("menuitem", { name: "Move down" }));
    await waitFor(() => expect(blocks()).toEqual([A, G, B]));
    // By hand only the menu moves it on a phone.
    expect(grip(G).getAttribute("draggable")).toBe(phone ? null : "true");
    expect(head(G).hasAttribute("tabindex")).toBe(!phone);
  });
});
