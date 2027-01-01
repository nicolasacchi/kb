// @vitest-environment jsdom
//
// The page gives the terminal its room: the left column and the right panel as a page mounts them, around a
// panel that fits its grid with the real rules. The pane's box is what the style sheets make of the modes on show.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@kb/ui/useCloseRequest", () => ({ useCloseRequest: vi.fn() }));
vi.mock("./rail/registerTabs", () => ({}));
vi.mock("../components/dispatch/ControlBanner", () => ({ ControlBanner: () => null }));
vi.mock("./needs/NeedsYouBanner", () => ({ NeedsYouBanner: () => null }));
const glyph = vi.hoisted(() => ({ width: null as number | null }));
vi.mock("./fitHost", async (orig) => ({
  ...(await orig<typeof import("./fitHost")>()),
  measureCharBox: () => (glyph.width === null ? null : { width: glyph.width, height: 18 }),
}));
vi.mock("./hub/useSwitchRows", () => ({ useSwitchRows: () => [] }));
vi.mock("./hub/HubSwitcher", () => ({
  HubSwitcher: ({ handle }: { handle: React.ReactNode }) => (
    <>
      {handle}
      <button data-testid="row">row</button>
      {/* What only the large column shows. */}
      <button className="kb-hubsw__more" data-testid="extra">
        more
      </button>
    </>
  ),
}));

import { browserId } from "./browserId";
import { WINDOW_SETTLE_MS, useGridActions } from "./GridControls";
import { HubFrame } from "./hub/HubFrame";
import { SWITCH_OPEN_KEY } from "./hub/switchModel";
import { announceLayout, onLayout } from "./layoutSignal";
import { exitPageFullscreen, togglePageFullscreen } from "./pageFullscreen";
import { rigFetch, type FetchRig } from "./phone/driveTestkit";
import { COL_LARGE, COL_MEDIUM, COL_SMALL, sizeName } from "./hub/columnLevels";
import { ROOM_COLS, paneCols, type SideMode } from "./paneRoom";
import { COLUMN_KEY, RAIL_MINI_KEY, RAIL_OPEN_KEY } from "./sideChoice";
import { TERM_FONT_KEY, __resetTermFont, readTermFont, writeTermFont } from "./termFont";
import { RAIL_TAB_KEY, TermShell } from "./TermShell";
import { useTermRail } from "./rail/context";
import { registerRailTab, resetRailTabs } from "./rail/registry";
import { clearDrafts, useDraft } from "./drafts";
import { ROOM_REST_MS, __resetPaneRoom, roomLook, useHoldsTwo } from "./usePaneRoom";

const widthBefore = window.innerWidth;
const setWidth = (value: number): void => {
  Object.defineProperty(window, "innerWidth", { configurable: true, writable: true, value });
};
/** The width the left column is laid out with, and the mode of the right panel. */
const sides = (): [number, SideMode] => [
  parseInt(screen.getByTestId("hub-frame").style.getPropertyValue("--hub-col-w"), 10),
  screen.getByTestId("term-shell").getAttribute("data-rail") as SideMode,
];
/** What is on show, "left/right". */
const shown = (): string => `${sizeName(sides()[0])}/${sides()[1]}`;

let qc: QueryClient;
let rig: FetchRig;
let grid: { cols: number; rows: number };
let writes: string[];
let heard: string[];
let stopHearing: () => void;

/** The terminal panel's fit, over a box that follows from what the page shows. */
function Grid(): null {
  useGridActions(
    {
      termId: "abcd1234",
      harness: "omp",
      viewer: "ws-abc1234567",
      owner: null,
      measureWindow: (font = readTermFont()) => {
        const [left, right] = sides();
        const cols = paneCols({ width: window.innerWidth, font, advance: null, dpr: 1, density: 1, renderer: "webgl", panes: 1 }, left, right);
        return { width: cols * 8, height: 720, font, cellW: 0.6, cellH: 1.3, cell: { w: 8, h: 18, dpr: 1 } };
      },
      say: () => undefined,
      fullscreen: false,
      live: true,
      canAutoFit: () => true,
      streamGrid: () => grid,
    },
    async () => true,
  );
  return null;
}
function Two(): React.ReactElement {
  return <output data-testid="two">{String(useHoldsTwo())}</output>;
}

const page = (termId = "abcd1234", panes?: number) => (
  <QueryClientProvider client={qc}>
    <MemoryRouter>
      <Two />
      <HubFrame termId={termId} panes={panes}>
        <TermShell termId={termId} harness="omp">
          <div key={termId} className="kb-term" data-testid="panel">
            <Grid />
          </div>
        </TermShell>
      </HubFrame>
    </MemoryRouter>
  </QueryClientProvider>
);

const pass = (ms: number): Promise<void> =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
/** Everything due after a gesture: the drag at rest, the grid's own wait, the list read and the take. */
const settle = (): Promise<void> => pass(ROOM_REST_MS + 4 * WINDOW_SETTLE_MS);
const resizeTo = (w: number): void => {
  setWidth(w);
  act(() => void window.dispatchEvent(new Event("resize")));
};
const takes = (): { cols: number }[] => rig.calls.filter((c) => c.url.endsWith("/take-size")).map((c) => c.json as { cols: number });
/** Open the page and forget what opening it did. */
async function openPage(width: number): Promise<ReturnType<typeof render>> {
  setWidth(width);
  const r = render(page());
  await settle();
  const last = takes().at(-1);
  if (last) grid = { cols: last.cols, rows: 40 };
  rig.calls.length = 0;
  heard.length = 0;
  writes.length = 0;
  return r;
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "requestAnimationFrame", "cancelAnimationFrame", "performance", "Date"] });
  vi.stubGlobal(
    "matchMedia",
    (q: string) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {} }) as unknown as MediaQueryList,
  );
  window.localStorage.clear();
  window.localStorage.setItem(SWITCH_OPEN_KEY, "1");
  __resetPaneRoom();
  __resetTermFont();
  grid = { cols: 120, rows: 40 };
  rig = rigFetch();
  qc = new QueryClient();
  const rows = (): unknown[] => [{ id: "abcd1234", ...grid, grid_owner: null, stale: false }];
  qc.setQueryDefaults(["terms"], { retry: false, queryFn: async () => rows() });
  qc.setQueryData(["terms"], rows(), { updatedAt: 1 });
  heard = [];
  stopHearing = onLayout((cause) => heard.push(cause));
  // Made once per browser, with its first ticket: no choice of the reader.
  browserId();
  writes = [];
  const set = Storage.prototype.setItem;
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(function (this: Storage, k: string, v: string) {
    writes.push(k);
    set.call(this, k, v);
  });
});
afterEach(() => {
  cleanup();
  stopHearing();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  window.localStorage.clear();
  setWidth(widthBefore);
  document.documentElement.removeAttribute("style");
});

describe("the side panels in a narrow window", () => {
  it("are shown shrunk from the first paint, and the stored choices are left alone", async () => {
    setWidth(900);
    render(page());
    expect(shown()).toBe("small/mini");
    await settle();
    expect(shown()).toBe("small/mini");
    expect(writes).toEqual([]);
    expect(heard).toEqual([]);
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBe("1");
    expect(window.localStorage.getItem(RAIL_OPEN_KEY)).toBeNull();
  });

  it("the right panel gives way first, then the left column to medium and then to small", async () => {
    await openPage(1600);
    const seen: string[] = [];
    for (const width of [1290, 1279, 983, 907]) {
      resizeTo(width);
      await settle();
      seen.push(shown());
    }
    expect(seen).toEqual(["large/open", "large/mini", "medium/mini", "small/mini"]);
    expect(writes).toEqual([]);
  });

  it("say what is shown: the column's handle offers the next size from there, the panel's strip to expand", async () => {
    await openPage(900);
    const handle = screen.getByTestId("hub-switch-toggle");
    expect(handle.getAttribute("aria-label")).toBe("Make the left column medium");
    expect(screen.getByTestId("term-rail-expand")).toBeTruthy();
  });

  it("a window made narrow shrinks both, one made wide again brings both back: one take each time", async () => {
    await openPage(1600);
    expect(shown()).toBe("large/open");
    resizeTo(900);
    await settle();
    expect(shown()).toBe("small/mini");
    expect(takes()).toHaveLength(1);
    expect(takes()[0].cols).toBe(paneCols({ width: 900, font: 14, advance: null, dpr: 1, density: 1, renderer: "webgl", panes: 1 }, COL_SMALL, "mini"));
    grid = { cols: takes()[0].cols, rows: 40 };
    resizeTo(1600);
    await settle();
    expect(shown()).toBe("large/open");
    expect(takes()).toHaveLength(2);
    expect(takes()[1].cols).toBe(paneCols({ width: 1600, font: 14, advance: null, dpr: 1, density: 1, renderer: "webgl", panes: 1 }, COL_LARGE, "open"));
    // Both came back together, by one announce.
    expect(heard).toEqual(["right-panel"]);
    expect(writes).toEqual([]);
  });

  it("an edge dragged back and forth over the limit changes the page once, and takes nothing until it rests", async () => {
    await openPage(1400);
    const seen: string[] = [shown()];
    for (let i = 0; i < 30; i += 1) {
      resizeTo(i % 2 ? 1500 : 1250);
      await pass(30);
      if (seen.at(-1) !== shown()) seen.push(shown());
    }
    expect(seen).toEqual(["large/open", "large/mini"]);
    expect(takes()).toEqual([]);
    await settle();
    // It rests at 1500, where both have room.
    expect(shown()).toBe("large/open");
    expect(takes()).toHaveLength(1);
  });

  it("decides at most once per animation frame, however many events arrive", async () => {
    await openPage(1400);
    resizeTo(890);
    resizeTo(880);
    expect(shown()).toBe("large/open");
    await pass(16);
    expect(shown()).toBe("small/mini");
  });

  it("two terminals side by side need the room twice", async () => {
    setWidth(1600);
    const r = render(page());
    expect(shown()).toBe("large/open");
    r.rerender(page("abcd1234", 2));
    expect(shown()).toBe("medium/mini");
    // The caller's gesture is the caller's to announce.
    expect(heard).toEqual([]);
    r.rerender(page("abcd1234", 1));
    expect(shown()).toBe("large/open");
  });
});

describe("an explicit click in a narrow window", () => {
  it("opens the panel, lets the other side give way, takes once, and holds until the window is narrower", async () => {
    const r = await openPage(1100);
    expect(shown()).toBe("large/mini");
    fireEvent.click(screen.getByTestId("term-rail-expand"));
    expect(shown()).toBe("small/open");
    expect(heard).toEqual(["right-panel"]);
    await settle();
    expect(takes()).toHaveLength(1);
    expect(document.activeElement).toBe(screen.getByTestId("term-rail-shrink"));
    expect(window.localStorage.getItem(RAIL_MINI_KEY)).toBe("0");
    expect(window.localStorage.getItem(SWITCH_OPEN_KEY)).toBe("1");
    // Another terminal, a wider window and back: still open.
    r.rerender(page("efgh5678"));
    expect(shown()).toBe("small/open");
    resizeTo(1300);
    await settle();
    resizeTo(1100);
    await settle();
    expect(shown()).toBe("small/open");
    resizeTo(1099);
    await settle();
    expect(shown()).toBe("large/mini");
  });

  it("the column's handle goes on from what is shown, and only that is stored", async () => {
    await openPage(900);
    const handle = screen.getByTestId("hub-switch-toggle");
    const stored = (): (string | null)[] => [COLUMN_KEY, SWITCH_OPEN_KEY].map((k) => window.localStorage.getItem(k));
    expect(stored()).toEqual([null, "1"]);
    fireEvent.click(handle);
    expect(shown()).toBe("medium/mini");
    expect(stored()).toEqual([String(COL_MEDIUM), "0"]);
    fireEvent.click(handle);
    expect(shown()).toBe("large/mini");
    expect(stored()).toEqual([String(COL_LARGE), "1"]);
    // He made it large here: it stays so until the window is narrower.
    resizeTo(899);
    await settle();
    expect(shown()).toBe("small/mini");
    expect(stored()).toEqual([String(COL_LARGE), "1"]);
    resizeTo(1600);
    await settle();
    expect(shown()).toBe("large/open");
    fireEvent.click(handle);
    expect(shown()).toBe("small/open");
    expect(stored()).toEqual([String(COL_SMALL), "0"]);
  });

  it("a closed panel stays closed, and Show panels opens it in full", async () => {
    window.localStorage.setItem(RAIL_OPEN_KEY, "0");
    await openPage(1000);
    expect(shown()).toBe("large/closed");
    resizeTo(1600);
    await settle();
    expect(shown()).toBe("large/closed");
    resizeTo(1000);
    await settle();
    fireEvent.click(screen.getByTestId("term-rail-toggle"));
    expect(shown()).toBe("small/open");
  });
});

describe("the text size", () => {
  it("a larger size shrinks the panels, a smaller one brings them back, one take each", async () => {
    await openPage(1440);
    act(() => void writeTermFont(24));
    await settle();
    expect(shown()).toBe("medium/mini");
    expect(heard).toEqual(["right-panel"]);
    expect(takes()).toHaveLength(1);
    grid = { cols: takes()[0].cols, rows: 40 };
    act(() => void writeTermFont(14));
    await settle();
    expect(shown()).toBe("large/open");
    expect(takes()).toHaveLength(2);
  });

  it("a size changed in another tab moves nothing here; this window's next resize reads it", async () => {
    await openPage(1300);
    window.localStorage.setItem(TERM_FONT_KEY, "24");
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: TERM_FONT_KEY, newValue: "24" })));
    await settle();
    expect(shown()).toBe("large/open");
    expect(takes()).toEqual([]);
    // Two steps there while this tab draws nothing: one frame answers both.
    for (const size of ["23", "22"]) {
      window.localStorage.setItem(TERM_FONT_KEY, size);
      act(() => void window.dispatchEvent(new StorageEvent("storage", { key: TERM_FONT_KEY, newValue: size })));
    }
    await settle();
    expect(shown()).toBe("large/open");
    resizeTo(1301);
    await settle();
    expect(shown()).toBe("small/mini");
    // And a step made here afterwards is this window's own again.
    act(() => void writeTermFont(9));
    await settle();
    expect(shown()).toBe("large/open");
  });
});

describe("focus inside a panel that changes by itself", () => {
  it("goes to the control that brings it back, and back again; elsewhere it stays", async () => {
    await openPage(1600);
    act(() => screen.getAllByRole("tab")[1].focus());
    resizeTo(1200);
    await settle();
    expect(document.activeElement).toBe(screen.getByTestId("term-rail-expand"));
    resizeTo(1600);
    await settle();
    expect(document.activeElement).toBe(screen.getByTestId("term-rail-shrink"));

    act(() => screen.getByTestId("extra").focus());
    resizeTo(900);
    await settle();
    expect(document.activeElement).toBe(screen.getByTestId("hub-switch-toggle"));
    // A row is there at every size.
    act(() => screen.getByTestId("row").focus());
    resizeTo(1600);
    await settle();
    resizeTo(900);
    await settle();
    expect(document.activeElement).toBe(screen.getByTestId("row"));

    act(() => (document.activeElement as HTMLElement).blur());
    resizeTo(1600);
    await settle();
    expect(document.activeElement).toBe(document.body);
  });
});

describe("text in a panel", () => {
  /** A field of the panel as they all are: its unsent text waits in `drafts.ts`. */
  function Field(): React.ReactElement {
    const [text, setText] = useDraft(useTermRail().termId, "test");
    return <textarea data-testid="draft" value={text} onChange={(e) => setText(e.target.value)} />;
  }
  const field = (): HTMLTextAreaElement => screen.getByTestId("draft");
  beforeEach(() => {
    registerRailTab({ id: "knowledge", label: "Knowledge", node: <Field /> });
    window.localStorage.setItem(RAIL_TAB_KEY, "knowledge");
  });
  afterEach(() => {
    resetRailTabs();
    clearDrafts();
  });

  it("a panel being typed in stays, the list gives the room, and one take follows; it shrinks at the next resize after that, and its text is back with it", async () => {
    await openPage(1600);
    act(() => field().focus());
    fireEvent.change(field(), { target: { value: "half a sentence" } });
    const same = field();
    resizeTo(1100);
    await settle();
    expect(shown()).toBe("small/open");
    expect(takes()).toHaveLength(1);
    resizeTo(1000);
    await settle();
    expect(shown()).toBe("small/open");
    expect(field()).toBe(same);
    expect(document.activeElement).toBe(same);
    // The focus is elsewhere: nothing moves until the window does.
    act(() => field().blur());
    await settle();
    expect(shown()).toBe("small/open");
    resizeTo(1001);
    await settle();
    expect(shown()).toBe("medium/mini");
    fireEvent.click(screen.getByTestId("term-rail-expand"));
    expect(field().value).toBe("half a sentence");
  });

  it("an empty field with the focus counts too, and a click on the other side does not take it", async () => {
    await openPage(1600);
    act(() => field().focus());
    resizeTo(1000);
    await settle();
    expect(shown()).toBe("small/open");
    expect(document.activeElement).toBe(field());
    fireEvent.click(screen.getByTestId("hub-switch-toggle"));
    expect(shown()).toBe("medium/open");
  });

  it("the operator's own Shrink works all the same", async () => {
    await openPage(1600);
    act(() => field().focus());
    fireEvent.click(screen.getByTestId("term-rail-shrink"));
    expect(shown()).toBe("large/mini");
  });

  it("a press in the other pane moves nothing while the button is down", async () => {
    const r = await openPage(1600);
    act(() => field().focus());
    resizeTo(1000);
    await settle();
    expect(shown()).toBe("small/open");
    // The press makes the other terminal the active one, and the field it was typed in is gone with the first.
    fireEvent.pointerDown(document.body);
    r.rerender(page("efgh5678"));
    await settle();
    expect(shown()).toBe("small/open");
    // The release got lost and another press comes: the decision still waits.
    fireEvent.pointerDown(document.body);
    fireEvent.pointerUp(document.body);
    await settle();
    expect(shown()).toBe("medium/mini");
  });

  it("another terminal shows its own field, and the first one's text is there when it is back", async () => {
    const r = await openPage(1600);
    fireEvent.change(field(), { target: { value: "for the first" } });
    r.rerender(page("efgh5678"));
    expect(field().value).toBe("");
    r.rerender(page());
    expect(field().value).toBe("for the first");
  });
});

describe("one pane or two", () => {
  it("a text size at which the window no longer holds two, or holds them again, tells the grids once each", async () => {
    window.localStorage.setItem(SWITCH_OPEN_KEY, "0");
    window.localStorage.setItem(RAIL_MINI_KEY, "1");
    window.localStorage.setItem(TERM_FONT_KEY, "17");
    __resetTermFont();
    await openPage(1040);
    const two = (): string | null => screen.getByTestId("two").textContent;
    expect([shown(), two()]).toEqual(["small/mini", "true"]);
    act(() => void writeTermFont(18));
    await settle();
    expect(two()).toBe("false");
    expect(heard).toEqual(["right-panel"]);
    act(() => void writeTermFont(14));
    await settle();
    expect([shown(), two()]).toEqual(["small/mini", "true"]);
    expect(heard).toEqual(["right-panel", "right-panel"]);
  });

  it("a list that gives way to a second pane hands its focus to the control that brings it back", async () => {
    const r = await openPage(1600);
    act(() => screen.getByTestId("extra").focus());
    r.rerender(page("abcd1234", 2));
    expect(shown()).toBe("medium/mini");
    expect(document.activeElement).toBe(screen.getByTestId("hub-switch-toggle"));
  });
});

describe("full screen", () => {
  it.each<[string, (el: HTMLElement) => void, (el: HTMLElement) => void]>([
    ["a pane that covers the window", (el) => el.setAttribute("data-kb-cover", ""), (el) => el.removeAttribute("data-kb-cover")],
    ["the Conversation view over the window", (el) => el.setAttribute("data-kb-reader", "full"), (el) => el.setAttribute("data-kb-reader", "pane")],
  ])("%s: nothing changes in it, and leaving it decides for the window there is", async (_name, enter, leave) => {
    await openPage(1600);
    const panel = screen.getByTestId("panel");
    act(() => enter(panel));
    resizeTo(900);
    await settle();
    expect(shown()).toBe("large/open");
    expect(screen.getByTestId("two").textContent).toBe("true");
    act(() => leave(panel));
    await settle();
    expect(shown()).toBe("small/mini");
  });

  it("one that ends after another pane took the cover over is decided for too", async () => {
    await openPage(1600);
    const panel = screen.getByTestId("panel");
    act(() => togglePageFullscreen(false));
    act(() => panel.setAttribute("data-kb-cover", ""));
    resizeTo(900);
    await settle();
    // The element that was watched goes with its terminal, and says nothing any more.
    const next = panel.parentElement!.appendChild(document.createElement("div"));
    act(() => {
      next.setAttribute("data-kb-cover", "");
      panel.removeAttribute("data-kb-cover");
    });
    await settle();
    expect(shown()).toBe("large/open");
    act(() => {
      next.remove();
      exitPageFullscreen();
    });
    await settle();
    expect(shown()).toBe("small/mini");
  });
});

describe("what covered the window", () => {
  it("goes with its terminal: the next one is decided for the window there is", async () => {
    const r = await openPage(1600);
    act(() => screen.getByTestId("panel").setAttribute("data-kb-reader", "full"));
    resizeTo(900);
    await settle();
    expect(shown()).toBe("large/open");
    r.rerender(page("efgh5678"));
    expect(shown()).toBe("small/mini");
  });

  it("left in a window widened meanwhile: the panels are back at once and one take goes out, not two", async () => {
    await openPage(900);
    const panel = screen.getByTestId("panel");
    act(() => panel.setAttribute("data-kb-reader", "full"));
    resizeTo(1600);
    await settle();
    expect(shown()).toBe("small/mini");
    rig.calls.length = 0;
    await act(async () => {
      panel.setAttribute("data-kb-reader", "pane");
      announceLayout("reader", "abcd1234");
    });
    expect(shown()).toBe("large/open");
    await settle();
    expect(takes().map((t) => t.cols)).toEqual([paneCols({ width: 1600, font: 14, advance: null, dpr: 1, density: 1, renderer: "webgl", panes: 1 }, COL_LARGE, "open")]);
  });
});

it("useHoldsTwo follows the window, whatever the panels show", async () => {
  await openPage(1600);
  const two = (): string | null => screen.getByTestId("two").textContent;
  expect(two()).toBe("true");
  resizeTo(700);
  await pass(16);
  expect(two()).toBe("false");
  resizeTo(1600);
  await pass(16);
  expect(two()).toBe("false");
  await settle();
  expect(two()).toBe("true");
});

it("leaves no terminal under its columns after any resize that shrank a panel", async () => {
  await openPage(1600);
  for (const w of [1320, 1200, 1050, 1010, 900]) {
    resizeTo(w);
    await settle();
    const [left, right] = sides();
    expect(paneCols({ width: w, font: 14, advance: null, dpr: 1, density: 1, renderer: "webgl", panes: 1 }, left, right), `${w}`).toBeGreaterThanOrEqual(ROOM_COLS);
  }
});

it("roomLook names the renderer the terminal is drawn with", () => {
  expect(roomLook().renderer).toBe("webgl");
  render(
    <div className="kb-term__view">
      <div className="xterm-rows" />
    </div>,
  );
  expect(roomLook().renderer).toBe("dom");
});

describe("the glyph's width", () => {
  const fonts = (loaded: boolean): void => void Object.defineProperty(document, "fonts", { configurable: true, value: { check: () => loaded, status: "loaded" } });
  afterEach(() => {
    glyph.width = null;
    Reflect.deleteProperty(document, "fonts");
  });

  it("is the measured one once the terminal's font is loaded, and never a stand-in's before that", () => {
    glyph.width = 11;
    expect(roomLook().advance).toBeNull();
    fonts(false);
    expect(roomLook().advance).toBeNull();
    fonts(true);
    expect(roomLook().advance).toBe(11);
  });

  it("decides what is shown: 1400 px hold both panels with 8 px columns, not with 10 px ones", async () => {
    fonts(true);
    glyph.width = 8;
    await openPage(1400);
    expect(shown()).toBe("large/open");
    glyph.width = 10;
    resizeTo(1399);
    await settle();
    expect(shown()).toBe("large/mini");
  });
});
