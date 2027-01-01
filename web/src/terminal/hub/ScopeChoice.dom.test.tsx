// @vitest-environment jsdom
//
// WINDOWS: the button at the head of the column that says and changes what the window is about, and the lines at its
// foot on the terminals it does not list.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation, useNavigate, type NavigateFunction } from "react-router-dom";

const m = vi.hoisted(() => ({
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
  live: { rows: [] as unknown[], loading: false } as { rows: unknown[]; loading: boolean; snoozed?: Map<string, unknown> },
}));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => m.live }));
vi.mock("../../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));
vi.mock("../enginePool", async () => ({ ...(await import("./openTestKit")), prepareTerminal: vi.fn() }));
vi.mock("../useOpenTerminals", () => import("./openTestKit"));
vi.mock("../starts/useTermStarts", () => ({ useTermStarts: () => undefined }));
vi.mock("../peek", () => ({ usePeekTrigger: () => ({ onPointerEnter() {}, onPointerLeave() {}, onFocus() {}, onBlur() {} }) }));

import { resetPlacesForTest } from "../groups/heldPlaces";
import { GROUPS_KEY } from "../groups/groupsApi";
import { __resetMarks, setMarks } from "../notify/attention";
import { awaitsKeyboard, dropFocusIntent } from "../focusIntent";
import { publishSplit } from "../split/splitPage";
import { onOpenElsewhere } from "../switcher/elsewhereSignal";
import { noteLast, resetVisitsForTest } from "../switcher/visits";
import { HubSwitcher } from "./HubSwitcher";
import { resetOpen } from "./openTestKit";
import { keepScope, resetScopeForTest } from "./scopeHere";
import { fixtureTerms } from "./switchTestKit";
import { fromHubState } from "./termHub";

const G = "g_0123456789ab";
const FONTS = { id: G, name: "Fonts", created_unix: 1, used_unix: 1, kept: true, heading: true };

let go: NavigateFunction;
/** The app, reduced to what this is about: the choice of the address is kept before anything makes a link. */
function Page() {
  const l = useLocation();
  go = useNavigate();
  keepScope(l.pathname, l.search);
  const id = /^\/terminals\/([^/]+)$/.exec(l.pathname)?.[1] ?? null;
  return (
    <>
      <HubSwitcher currentId={id} />
      {id === null ? null : <textarea key={id} className="xterm-helper-textarea" data-testid="typing" />}
      <div data-testid="where" data-state={JSON.stringify(l.state ?? null)}>
        {l.pathname + l.search}
      </div>
    </>
  );
}
function open(at: string, state?: unknown, groups: object[] = []): void {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  qc.setQueryData(GROUPS_KEY, { rev: 1, groups });
  const [pathname, search = ""] = at.split("?");
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/terminals", { pathname, search: search === "" ? "" : `?${search}`, state }]} initialIndex={1}>
        <Page />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}
const where = () => screen.getByTestId("where").textContent;
const state = () => JSON.parse(screen.getByTestId("where").dataset.state ?? "null") as unknown;
const button = () => screen.getByTestId("scope-choice");
const items = () => {
  if (screen.queryByRole("menu") === null) fireEvent.click(button());
  return screen.getAllByRole("menuitem");
};
const nameOf = (el: Element) => el.querySelector(".kb-menu__label")?.textContent ?? "";
const choose = (name: string) => fireEvent.click(items().find((i) => nameOf(i) === name)!);

beforeEach(() => {
  m.terms = { terms: fixtureTerms(), isLoading: false, isError: false };
  m.live = { rows: [], loading: false };
  window.localStorage.clear();
  resetPlacesForTest();
  resetScopeForTest();
  resetVisitsForTest();
  vi.stubGlobal("fetch", vi.fn(() => new Promise(() => {})));
});
afterEach(() => {
  cleanup();
  resetOpen();
  act(() => {
    __resetMarks();
    publishSplit(null);
  });
  vi.unstubAllGlobals();
});

describe("the choice", () => {
  it("is one button with the name of what the window is about", () => {
    open("/terminals/b");
    expect(button().getAttribute("aria-label")).toBe("This window shows: Everything");
    cleanup();
    open("/terminals/b?project=p1");
    expect(button().textContent).toBe("p1");
    cleanup();
    open(`/terminals/b?group=${G}`, null, [FONTS]);
    expect(button().textContent).toBe("Fonts");
  });

  it("lists everything, the groups and the projects as links, each with who waits there", () => {
    act(() => setMarks({ b: { asks: false, finishedUnseen: true } }));
    open("/terminals/b?project=p1", null, [FONTS]);
    expect(items().map((i) => [nameOf(i), i.getAttribute("href"), i.parentElement?.querySelector(".kb-menu__reason")?.textContent ?? ""])).toEqual([
      ["Everything", "/terminals", "2 need you \u00b7 1 finished"],
      ["Fonts", `/terminals?group=${G}`, ""],
      ["p1", "/terminals?project=p1", "1 needs you \u00b7 1 finished"],
      ["p2", "/terminals?project=p2", "1 needs you"],
    ]);
    expect(items().filter((i) => i.getAttribute("aria-current") === "true").map(nameOf)).toEqual(["p1"]);
    expect(screen.getByRole("menu").textContent).toContain("Shift+click opens a new window.");
  });

  it("the open terminal stays when it belongs to the new choice; Back undoes it, and Close has no list to go back to", () => {
    open("/terminals/b", fromHubState(1));
    choose("p1");
    expect(where()).toBe("/terminals/b?project=p1");
    expect(state()).toBeNull();
    act(() => void go(-1));
    expect(where()).toBe("/terminals/b");
    expect(state()).toEqual(fromHubState(1));
  });

  it("with two on the page both stay when the active one belongs to it", () => {
    open("/terminals/c?beside=b");
    act(() => publishSplit({ pageId: "c", ids: ["c", "b"], active: "c", shown: ["c", "b"], activate: () => {} }));
    choose("p2");
    expect(where()).toBe("/terminals/c?project=p2&beside=b");
    expect(state()).toEqual({ pane: "c" });
  });

  it("else the last terminal of that choice opens, or its list", () => {
    noteLast("project:p2", "c");
    open("/terminals/b?project=p1");
    choose("p2");
    expect(where()).toBe("/terminals/c?project=p2");
    cleanup();
    resetVisitsForTest();
    open("/terminals/b?project=p1");
    choose("p2");
    expect(where()).toBe("/terminals?project=p2");
  });

  it("the keyboard goes along from the terminal to the one that opens; chosen by keys it stays on the button", () => {
    noteLast("project:p2", "c");
    open("/terminals/b?project=p1");
    act(() => screen.getByTestId("typing").focus());
    // What a mouse press does: the browser focuses the button between its two events.
    fireEvent.mouseDown(button(), { detail: 1 });
    act(() => button().focus());
    fireEvent.click(button(), { detail: 1 });
    fireEvent.click(items().find((i) => nameOf(i) === "p2")!, { detail: 1 });
    expect(where()).toBe("/terminals/c?project=p2");
    expect(awaitsKeyboard("c")).toBe(true);
    act(() => dropFocusIntent());
    noteLast("project:p1", "b");
    choose("p1");
    expect(where()).toBe("/terminals/b?project=p1");
    expect(awaitsKeyboard("b")).toBe(false);
    expect(document.activeElement).toBe(button());
  });

  it("the same choice again changes nothing", () => {
    open("/terminals/b?project=p1", fromHubState(1));
    choose("p1");
    expect(where()).toBe("/terminals/b?project=p1");
    expect(state()).toEqual(fromHubState(1));
  });
});

describe("the foot", () => {
  const line = () => screen.queryByTestId("elsewhere-line");
  const visitor = () => screen.queryByTestId("visitor-line");

  it("says how many need him elsewhere, and opens the list there", () => {
    open("/terminals/b?project=p1");
    expect(line()?.getAttribute("aria-label")).toBe("Elsewhere: 1 needs you");
    const asked = vi.fn();
    const off = onOpenElsewhere(asked);
    // The press leaves the keyboard where it is.
    expect(fireEvent.mouseDown(line()!)).toBe(false);
    fireEvent.click(line()!);
    off();
    expect(asked).toHaveBeenCalledTimes(1);
    expect(where()).toBe("/terminals/b?project=p1");
  });

  it("no line for nobody: not for a snoozed one, a finished one or one that is on the page, nor in a window of everything", () => {
    m.live.snoozed = new Map([["s-e", 1]]);
    act(() => setMarks({ c: { asks: false, finishedUnseen: true } }));
    open("/terminals/b?project=p1");
    expect(line()).toBeNull();
    expect(visitor()).toBeNull();
    cleanup();
    m.live = { rows: [], loading: false };
    open("/terminals/e?project=p1");
    expect(line()).toBeNull();
    cleanup();
    open("/terminals/b");
    expect(line()).toBeNull();
    expect(screen.queryByTestId("column-foot")).toBeNull();
  });

  it("a terminal from elsewhere that is open here is said, with the way to its own window", () => {
    open("/terminals/c?project=p1");
    expect(visitor()?.textContent).toBe("Open here, not in p1 Show p2");
    const show = screen.getByRole("link", { name: "Show p2" });
    expect(show.getAttribute("href")).toBe("/terminals/c?project=p2");
    // The link goes, so a press does not take the keyboard from the terminal.
    expect(fireEvent.mouseDown(show)).toBe(false);
    fireEvent.click(show);
    expect(where()).toBe("/terminals/c?project=p2");
    expect(visitor()).toBeNull();
    expect(button().textContent).toBe("p2");
  });

  it("one that stands in a group leads to the group", () => {
    m.terms.terms = fixtureTerms().map((t) => (t.id === "c" ? { ...t, group: G, group_name: "Fonts" } : t));
    open("/terminals/c?project=p1");
    expect(screen.getByRole("link", { name: "Show Fonts" }).getAttribute("href")).toBe(`/terminals/c?group=${G}`);
  });
});
