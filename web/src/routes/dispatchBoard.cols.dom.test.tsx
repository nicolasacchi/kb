// @vitest-environment jsdom
//
// BOARDCOLS - the board route's Columns layout: the toggle and its URL/stored mirror, the five columns, the
// consent card in Waiting (approve runs through the same action key as the list), `?act=` highlight and the
// missing-act note.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import type { DispatchAct } from "../api/dispatch";

const NOW = Math.floor(Date.now() / 1000);
const runs: string[] = [];
let acts: DispatchAct[] = [];

vi.mock("../hooks/useDocumentTitle", () => ({ useDocumentTitle: () => {} }));
vi.mock("../hooks/useDispatch", () => ({
  useDispatch: () => ({ status: "ready", deniedStatus: null, error: null, acts, policy: { paused: false, hands_off: [] }, truncated: false }),
  useDispatchRules: () => null,
}));
vi.mock("../hooks/useDispatchActions", () => ({
  useDispatchActions: () => ({
    busy: () => false,
    anyBusy: false,
    error: () => null,
    run: async (key: string) => {
      runs.push(key);
    },
  }),
}));
vi.mock("../hooks/useKeysOffers", () => ({ useKeysOffers: () => [] }));
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false, error: false }) }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));
vi.mock("../hooks/useNowTick", () => ({ useNowTick: () => NOW * 1000 }));
vi.mock("../components/ConfirmProvider", () => ({ useConfirm: () => async () => true }));

import DispatchBoardRoute from "./dispatchBoard";

function act(seq: number, over: Partial<DispatchAct> = {}): DispatchAct {
  return {
    seq,
    id: `d-${seq}`,
    at: NOW - 600,
    state_at: NOW - 180,
    kind: "send",
    actor: { label: "claimed", kind: "session", id: `s-${seq}`, harness: "claude", strength: "claimed" },
    to: { session_id: "s-target", harness: "omp", cwd_basename: "repo" },
    parent: null,
    depth: 0,
    root: `d-${seq}`,
    consent: "operator",
    state: "delivered",
    unconfirmed: false,
    text: "",
    body: { scrubbed: `text ${seq}`, sha256: "0", len: 6 },
    ...over,
  };
}

function Where() {
  const l = useLocation();
  return <span data-testid="where">{l.pathname + l.search}</span>;
}

function mount(url: string) {
  return render(
    <MemoryRouter initialEntries={[url]}>
      <DispatchBoardRoute />
      <Where />
    </MemoryRouter>,
  );
}

beforeEach(() => {
  runs.length = 0;
  localStorage.clear();
  acts = [
    act(1, { state: "pending-operator", expires_at: NOW + 200, state_at: NOW - 600 }),
    act(2, { state: "delivered" }),
    act(3, { state: "queued" }),
    act(4, { state: "replied" }),
    act(5, { state: "expired" }),
  ];
  Element.prototype.scrollIntoView = vi.fn();
});
afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("Columns layout", () => {
  it("is List by default: the Needs-you section and no columns", () => {
    mount("/dispatch");
    expect(screen.getByTestId("dispatch-needs")).toBeTruthy();
    expect(screen.queryByTestId("dispatch-columns")).toBeNull();
    expect(screen.getByTestId("dispatch-view-toggle")).toBeTruthy();
  });

  it("toggles to Columns, mirrors it in the URL, remembers it and toggles back", () => {
    mount("/dispatch?session=s-2");
    fireEvent.click(within(screen.getByTestId("dispatch-view-toggle")).getByRole("button", { name: "Columns" }));
    expect(screen.getByTestId("where").textContent).toBe("/dispatch?session=s-2&view=columns");
    expect(localStorage.getItem("kb.dispatch.view")).toBe("columns");
    expect(screen.getByTestId("dispatch-columns")).toBeTruthy();
    expect(screen.queryByTestId("dispatch-needs")).toBeNull();
    fireEvent.click(within(screen.getByTestId("dispatch-view-toggle")).getByRole("button", { name: "List" }));
    expect(screen.getByTestId("where").textContent).toBe("/dispatch?session=s-2");
    expect(localStorage.getItem("kb.dispatch.view")).toBeNull();
    expect(screen.queryByTestId("dispatch-columns")).toBeNull();
  });

  it("uses the stored choice when the URL is silent and mirrors it into the URL", () => {
    localStorage.setItem("kb.dispatch.view", "columns");
    mount("/dispatch?session=s-2");
    expect(screen.getByTestId("dispatch-columns")).toBeTruthy();
    expect(screen.getByTestId("where").textContent).toBe("/dispatch?session=s-2&view=columns");
  });

  it("puts every act in its column with its state age", () => {
    mount("/dispatch?view=columns");
    const col = (id: string) => screen.getByTestId(`dispatch-col-${id}`);
    expect(within(col("waiting")).getByTestId("dispatch-needs-row").getAttribute("data-act-id")).toBe("d-1");
    expect(within(col("queued")).getAllByTestId("dispatch-card").map((c) => c.getAttribute("data-act-id"))).toEqual(["d-3"]);
    expect(within(col("delivered")).getAllByTestId("dispatch-card").map((c) => c.getAttribute("data-act-id"))).toEqual(["d-2"]);
    expect(within(col("done")).getAllByTestId("dispatch-card").map((c) => c.getAttribute("data-act-id"))).toEqual(["d-4"]);
    expect(within(col("closed")).getAllByTestId("dispatch-card").map((c) => c.getAttribute("data-act-id"))).toEqual(["d-5"]);
    expect(within(col("delivered")).getByTestId("dispatch-card-age").textContent).toBe("for 3 min");
  });

  it("approves from the Waiting column through the same action as the list", () => {
    mount("/dispatch?view=columns");
    const row = within(screen.getByTestId("dispatch-col-waiting")).getByTestId("dispatch-needs-row");
    expect(within(row).getByRole("button", { name: "Approve d-1" })).toBeTruthy();
    expect(within(row).getByTestId("dispatch-needs-left").textContent).toMatch(/^expires in /);
    fireEvent.click(within(row).getByRole("button", { name: "Approve d-1" }));
    expect(runs).toEqual(["approve:d-1"]);
  });

  it("the phone switcher shows one column at a time and counts on the tabs", () => {
    mount("/dispatch?view=columns");
    const tabs = screen.getByRole("tablist", { name: "Act state" });
    expect(within(tabs).getAllByRole("tab")).toHaveLength(5);
    expect(screen.getByTestId("dispatch-col-waiting").getAttribute("data-active")).toBe("true");
    fireEvent.click(screen.getByTestId("dispatch-tab-closed"));
    expect(screen.getByTestId("dispatch-col-closed").getAttribute("data-active")).toBe("true");
    expect(screen.getByTestId("dispatch-col-waiting").getAttribute("data-active")).toBe("false");
    expect(screen.getByTestId("dispatch-tab-closed").textContent).toContain("1");
  });

  it("opens the column holding ?act= first, so a phone shows the act", () => {
    mount("/dispatch?view=columns&act=d-5");
    expect(screen.getByTestId("dispatch-col-closed").getAttribute("data-active")).toBe("true");
    expect(screen.getByTestId("dispatch-col-waiting").getAttribute("data-active")).toBe("false");
    cleanup();
    mount("/dispatch?view=columns&act=d-2");
    expect(screen.getByTestId("dispatch-col-delivered").getAttribute("data-active")).toBe("true");
    cleanup();
    mount("/dispatch?view=columns&act=d-1");
    expect(screen.getByTestId("dispatch-col-waiting").getAttribute("data-active")).toBe("true");
  });

  it("the approved card leaves Waiting when the re-read brings the queued state, without a reload", () => {
    const { rerender } = mount("/dispatch?view=columns");
    const waiting = screen.getByTestId("dispatch-col-waiting");
    fireEvent.click(within(waiting).getByRole("button", { name: "Approve d-1" }));
    expect(runs).toEqual(["approve:d-1"]);
    acts = acts.map((a) => (a.id === "d-1" ? { ...a, state: "queued", state_at: NOW } : a));
    rerender(
      <MemoryRouter initialEntries={["/dispatch?view=columns"]}>
        <DispatchBoardRoute />
        <Where />
      </MemoryRouter>,
    );
    expect(within(screen.getByTestId("dispatch-col-waiting")).queryAllByTestId("dispatch-needs-row")).toHaveLength(0);
    expect(
      within(screen.getByTestId("dispatch-col-queued")).getAllByTestId("dispatch-card").map((c) => c.getAttribute("data-act-id")),
    ).toContain("d-1");
  });
});

describe("?act= address", () => {
  it("highlights and scrolls to the act in the list view", () => {
    mount("/dispatch?act=d-2");
    const row = document.querySelector('[data-testid="dispatch-act"][data-act-id="d-2"]') as HTMLElement;
    expect(row.getAttribute("data-highlight")).toBe("true");
    expect(document.querySelector('[data-testid="dispatch-act"][data-act-id="d-3"]')?.getAttribute("data-highlight")).toBeNull();
    expect(Element.prototype.scrollIntoView).toHaveBeenCalled();
    expect(screen.queryByTestId("dispatch-act-missing")).toBeNull();
  });

  it("highlights the card in the columns view and does not filter", () => {
    mount("/dispatch?view=columns&act=d-4");
    const card = within(screen.getByTestId("dispatch-col-done")).getByTestId("dispatch-card");
    expect(card.getAttribute("data-highlight")).toBe("true");
    expect(screen.getAllByTestId("dispatch-card").length).toBe(4);
  });

  it("says the filter hides an act that is in the read but outside the session filter", () => {
    mount("/dispatch?session=s-2&act=d-3");
    expect(screen.getByTestId("dispatch-act-hidden").textContent).toContain("d-3 is hidden by this filter");
    expect(screen.queryByTestId("dispatch-act-missing")).toBeNull();
    fireEvent.click(within(screen.getByTestId("dispatch-act-hidden")).getByRole("button", { name: "Show all" }));
    expect(screen.queryByTestId("dispatch-act-hidden")).toBeNull();
  });

  it("says so, quietly, when the act is not in the newest 200", () => {
    mount("/dispatch?act=d-99");
    expect(screen.getByTestId("dispatch-act-missing").textContent).toBe("act d-99 is not in the newest 200");
  });
});
