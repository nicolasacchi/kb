// The room rule as a table: window width, text size, what the operator chose, what is shown.
import { describe, expect, it } from "vitest";
import {
  PANE_DIVIDER_PX,
  PANE_MIN_COLS,
  ROOM_COLS,
  ROOM_START,
  chooseInRoom,
  decideRoom,
  holdsPanes,
  minPanePx,
  paneCols,
  type Room,
  type RoomInput,
  type SideMode,
} from "./paneRoom";

const LOOK = { font: 14, advance: null, dpr: 1, density: 1, renderer: "webgl" as const };
const at = (width: number, left: SideMode = "open", right: SideMode = "open", over: Partial<RoomInput> = {}): RoomInput => ({
  ...LOOK,
  width,
  panes: 1,
  chosen: { left, right },
  typing: { left: false, right: false },
  ...over,
});
/** What is shown, "left/right". */
const shown = (room: Room, now: RoomInput): string =>
  (["left", "right"] as const).map((s) => (room[s] ? "mini" : now.chosen[s])).join("/");
const fresh = (now: RoomInput): string => shown(decideRoom(ROOM_START, now, false), now);

describe("paneCols: the columns beside the panels, as the browser lays them out", () => {
  // Measured in a browser at text size 14, scale factor 1: the grid "Fit to window" planned.
  it.each<[number, SideMode, SideMode, number]>([
    [1000, "open", "open", 40],
    [1000, "mini", "open", 71],
    [1000, "open", "mini", 78],
    [1000, "mini", "mini", 108],
    [1000, "open", "closed", 84],
    [1000, "mini", "closed", 114],
    [1100, "open", "open", 52],
    [1100, "mini", "open", 83],
    [1100, "open", "mini", 90],
    [1280, "open", "open", 75],
    [1280, "mini", "open", 106],
    [1440, "open", "open", 95],
    [1440, "mini", "closed", 169],
  ])("%i px, %s/%s: %i columns", (width, left, right, cols) => {
    // The slack beside the last column is under one cell, so the plan is within one column of it.
    expect(Math.abs(paneCols(at(width), left, right) - cols)).toBeLessThanOrEqual(1);
  });

  it("the density scales the paddings, not the panels", () => {
    // Measured the same way: the view is 785 px wide.
    expect(paneCols(at(1440, "open", "open", { density: 0.85 }), "open", "open")).toBe(96);
    expect(paneCols(at(1440, "open", "open", { density: 1.2 }), "open", "open")).toBeLessThan(paneCols(at(1440), "open", "open"));
  });

  it("two panes share the room, less the divider", () => {
    const one = paneCols(at(1000), "mini", "mini");
    expect(paneCols(at(2000, "mini", "mini", { panes: 2 }), "mini", "mini")).toBeGreaterThan(one);
    expect(paneCols(at(1000, "mini", "mini", { panes: 2 }), "mini", "mini")).toBeLessThan(one / 2);
  });
});

describe("the width of a column, at every text size", () => {
  // Measured in a browser that rounds glyphs to whole px: [text size, glyph], and the rendered columns are as wide at scale factor 1.
  const GLYPHS: [number, number][] = [
    [9, 5], [10, 6], [11, 7], [12, 7], [13, 8], [14, 8], [15, 9], [16, 10],
    [17, 10], [18, 11], [19, 11], [20, 12], [21, 13], [22, 13], [23, 14], [24, 14],
  ];

  it.each(GLYPHS)("%i px text: columns of %i px", (font, advance) => {
    const look = { font, advance, dpr: 1, density: 1, renderer: "webgl" as const };
    // 1000 px less both mini strips and the panel's own frame and scrollbar.
    expect(paneCols({ ...look, width: 1000, panes: 1 }, "mini", "mini")).toBe(Math.floor((1000 - 104 - 32) / advance));
    expect(minPanePx(look)).toBe(PANE_MIN_COLS * advance + 32);
    // Two panes are held exactly while each has its columns.
    const pane = (1000 - 104 - PANE_DIVIDER_PX) / 2;
    expect(holdsPanes(1000, look, 2)).toBe(pane - 32 >= PANE_MIN_COLS * advance);
  });

  it("at 18 px a 1000 px window cannot hold two panes of 40 columns, with the font loaded or not", () => {
    expect(holdsPanes(1000, { ...LOOK, font: 18, advance: 11 }, 2)).toBe(false);
    expect(holdsPanes(1000, { ...LOOK, font: 18, advance: null }, 2)).toBe(false);
  });

  it("a scale factor is applied to the glyph as the terminal does it", () => {
    // Measured the same way at 18 px text: 10.4, 10.67 and 11 CSS px a column.
    for (const [dpr, column] of [[1.25, 13 / 1.25], [1.5, 16 / 1.5], [2, 11]] as const) {
      expect(minPanePx({ font: 18, advance: 11, dpr, density: 1, renderer: "webgl" as const }), `${dpr}`).toBe(Math.round(PANE_MIN_COLS * column) + 32);
    }
  });

  it("the DOM fallback keeps the fraction of a glyph the WebGL renderer cuts off", () => {
    const look = { ...LOOK, advance: 8.4 };
    expect(minPanePx({ ...look, renderer: "dom" })).toBe(PANE_MIN_COLS * 8.4 + 32);
    expect(minPanePx(look)).toBe(PANE_MIN_COLS * 8 + 32);
  });

  it("before the font is loaded no size is counted narrower than it will be, whether the browser rounds glyphs or not", () => {
    for (const [font, rounded] of GLYPHS) {
      for (const dpr of [1, 1.25, 1.5, 2, 3]) {
        const guess = minPanePx({ font, advance: null, dpr, density: 1, renderer: "webgl" as const });
        for (const advance of [rounded, font * 0.6]) {
          expect(guess, `${font} ${dpr} ${advance}`).toBeGreaterThanOrEqual(minPanePx({ font, advance, dpr, density: 1, renderer: "webgl" as const }));
        }
      }
    }
  });
});

describe("decideRoom: what a freshly opened page shows", () => {
  it.each<[number, number, SideMode, SideMode, string]>([
    // width, text size, chosen left, chosen right, shown
    [1000, 14, "open", "open", "mini/mini"],
    [1000, 14, "mini", "open", "mini/mini"],
    [1000, 14, "open", "mini", "mini/mini"],
    [1000, 14, "open", "closed", "open/closed"],
    [1000, 14, "mini", "closed", "mini/closed"],
    [1100, 14, "open", "open", "open/mini"],
    [1100, 14, "mini", "open", "mini/open"],
    [1280, 14, "open", "open", "open/mini"],
    [1280, 14, "mini", "open", "mini/open"],
    [1440, 14, "open", "open", "open/open"],
    [1000, 9, "open", "open", "open/mini"],
    [1100, 9, "open", "open", "open/open"],
    [1440, 24, "open", "open", "mini/mini"],
    // 80 columns can never fit: both are shrunk, and a closed one stays closed.
    [900, 24, "open", "open", "mini/mini"],
    [900, 24, "open", "closed", "mini/closed"],
  ])("%i px at %i px text, chosen %s/%s: %s", (width, font, left, right, want) => {
    expect(fresh(at(width, left, right, { font }))).toBe(want);
  });

  it("shows no terminal under 80 columns while a panel could still give way", () => {
    for (const font of [9, 11, 14, 18, 24]) {
      for (let width = 861; width <= 2600; width += 13) {
        const now = at(width, "open", "open", { font });
        const room = decideRoom(ROOM_START, now, false);
        const cols = paneCols(now, room.left ? "mini" : "open", room.right ? "mini" : "open");
        if (cols < ROOM_COLS) expect([width, font, room.left, room.right]).toEqual([width, font, true, true]);
        // The right panel goes first and comes back last.
        if (room.left) expect(room.right).toBe(true);
      }
    }
  });

  it("two terminals need the room twice", () => {
    expect(fresh(at(1600))).toBe("open/open");
    expect(fresh(at(1600, "open", "open", { panes: 2 }))).toBe("mini/mini");
    expect(fresh(at(1800, "open", "open", { panes: 2 }))).toBe("open/mini");
    expect(fresh(at(2200, "open", "open", { panes: 2 }))).toBe("open/open");
  });
});

/** The narrowest window that shows both panels open, by walking down from a wide one. */
const limit = (() => {
  let w = 1600;
  while (fresh(at(w - 1)) === "open/open") w -= 1;
  return w;
})();

describe("decideRoom: calm at the limit", () => {
  it("a shrunk panel waits for spare columns before it comes back", () => {
    const shrunk = decideRoom(ROOM_START, at(limit - 1), false);
    expect(shrunk.right).toBe(true);
    // Four columns of 8 px.
    expect(decideRoom(shrunk, at(limit + 31), false).right).toBe(true);
    expect(decideRoom(shrunk, at(limit + 32), false).right).toBe(false);
    // One that never shrank stays open at the same width.
    expect(decideRoom(ROOM_START, at(limit + 4), false).right).toBe(false);
  });

  it("an edge dragged back and forth over the limit shrinks the panel once and brings nothing back until it rests", () => {
    let room = ROOM_START;
    const seen: string[] = [];
    for (let i = 0; i < 40; i += 1) {
      const now = at(limit + (i % 2 ? 200 : -10));
      room = decideRoom(room, now, true);
      const s = shown(room, now);
      if (seen.at(-1) !== s) seen.push(s);
    }
    expect(seen).toEqual(["open/mini"]);
    expect(shown(decideRoom(room, at(limit + 200), false), at(limit + 200))).toBe("open/open");
  });

  it("answers the same object when nothing changed", () => {
    const room = decideRoom(ROOM_START, at(1100), false);
    expect(decideRoom(room, at(1101), false)).toBe(room);
  });
});

describe("decideRoom: an explicit click wins", () => {
  it("a panel opened in a narrow window stays open until the window is narrower than at the click", () => {
    const now = at(1100);
    let room = chooseInRoom(decideRoom(ROOM_START, now, false), "right", "open", 1100);
    room = decideRoom(room, now, false);
    // The other side gives way for it.
    expect(shown(room, now)).toBe("mini/open");
    for (const width of [1150, 1100, 1300, 1100]) {
      room = decideRoom(room, at(width), true);
      expect(room.right, `${width}`).toBe(false);
    }
    room = decideRoom(room, at(1099), true);
    expect(room.right).toBe(true);
    // The click is spent: the old width does not bring it back.
    expect(decideRoom(room, at(1100), false).right).toBe(true);
  });

  it("both opened by a click stay open together, however little is left", () => {
    let room = decideRoom(ROOM_START, at(1000), false);
    room = decideRoom(chooseInRoom(room, "right", "open", 1000), at(1000), false);
    room = decideRoom(chooseInRoom(room, "left", "open", 1000), at(1000), false);
    expect(shown(room, at(1000))).toBe("open/open");
  });

  it("shrinking or closing it ends the click", () => {
    for (const mode of ["mini", "closed"] as const) {
      let room = decideRoom(chooseInRoom(ROOM_START, "right", "open", 1100), at(1100), false);
      room = decideRoom(chooseInRoom(room, "right", mode, 1100), at(1100, "open", mode), false);
      expect(room.pins.right, mode).toBeNull();
      // The left column has its room again.
      expect(room.left, mode).toBe(false);
    }
  });
});

describe("decideRoom: a panel the operator is typing in", () => {
  const right = { typing: { left: false, right: true } };
  const left = { typing: { left: true, right: false } };
  it.each<[number, SideMode, SideMode, Partial<RoomInput>, string]>([
    // The other one gives the room instead, where it can.
    [1100, "open", "open", right, "mini/open"],
    [1100, "open", "open", left, "open/mini"],
    [1000, "open", "open", left, "open/mini"],
    // Nothing else to give: the terminal stays narrow.
    [1000, "mini", "open", right, "mini/open"],
    [1000, "open", "closed", { ...left, font: 24 }, "open/closed"],
    [1000, "open", "open", { typing: { left: true, right: true } }, "open/open"],
  ])("%i px, chosen %s/%s, %j: %s", (width, l, r, over, want) => {
    expect(fresh(at(width, l, r, over))).toBe(want);
  });

  it("shrinks at the next decision after that, and the other side has its room back", () => {
    const room = decideRoom(ROOM_START, at(1100, "open", "open", right), false);
    expect(shown(room, at(1100))).toBe("mini/open");
    expect(shown(decideRoom(room, at(1100), false), at(1100))).toBe("open/mini");
  });

  it("is no pin: it gives way to the operator's own shrink like any other", () => {
    let room = decideRoom(ROOM_START, at(1000, "open", "open", right), false);
    room = decideRoom(chooseInRoom(room, "right", "mini", 1000), at(1000, "open", "mini", right), false);
    expect(room.right).toBe(false);
    expect(room.pins.right).toBeNull();
  });
});

describe("the room for two panes", () => {
  it("does not depend on what the panels show or chose", () => {
    const wide = 2 * minPanePx(LOOK) + PANE_DIVIDER_PX + (1000 - 896);
    expect(holdsPanes(wide, LOOK, 2)).toBe(true);
    expect(holdsPanes(wide - 2, LOOK, 2)).toBe(false);
    expect(holdsPanes(300, LOOK, 1)).toBe(true);
    for (const left of ["open", "mini"] as const) {
      for (const right of ["open", "mini", "closed"] as const) {
        expect(decideRoom(ROOM_START, at(wide, left, right), false).two).toBe(true);
        expect(decideRoom(ROOM_START, at(wide - 2, left, right), false).two).toBe(false);
      }
    }
  });

  it("a pane at its minimum has the minimum of columns, at every text size and scale", () => {
    for (const font of [9, 14, 24]) {
      for (const dpr of [1, 1.25, 1.5, 2]) {
        const look = { font, advance: null, dpr, density: 1, renderer: "webgl" as const };
        const width = minPanePx(look) + (1000 - 896);
        expect(paneCols({ ...look, width, panes: 1 }, "mini", "mini"), `${font} ${dpr}`).toBe(PANE_MIN_COLS);
      }
    }
  });

  it("is lost at once and comes back at rest with columns to spare", () => {
    const wide = 2 * minPanePx(LOOK) + PANE_DIVIDER_PX + (1000 - 896);
    const one = decideRoom(ROOM_START, at(wide - 2), true);
    expect(one.two).toBe(false);
    expect(decideRoom(one, at(wide + 300), true).two).toBe(false);
    expect(decideRoom(one, at(wide), false).two).toBe(false);
    expect(decideRoom(one, at(wide + 300), false).two).toBe(true);
  });
});

// The widths above are constants, so that a decision reads no layout. The style sheets are where they come from.
describe("the widths are the style sheets'", () => {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
  const css = (rel: string): string =>
    fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8").replace(/\/\*[\s\S]*?\*\//g, "").replace(/\s+/g, " ");

  it("the left column, the shell and the right panel", () => {
    const hub = css("../styles/hubSwitcher.css");
    expect(hub).toContain("--hub-switch-w: 18rem;");
    expect(hub).toContain("grid-template-columns: var(--hub-switch-w) minmax(0, 1fr); align-items: start; gap: var(--pad-2);");
    expect(hub).toContain('.kb-hubframe[data-rail="1"] { grid-template-columns: 44px minmax(0, 1fr); gap: 0; }');
    expect(hub).toContain('.kb-hubframe[data-rail="1"] .kb-termshell { padding-right: var(--pad-2); padding-left: 0; }');
    expect(hub).toContain('.kb-termshell[data-rail="open"] .kb-termshell__body { gap: var(--pad-2); }');
    const shell = css("./termShell.css");
    expect(shell).toContain("padding: var(--pad-2) var(--pad-3);");
    expect(shell).toContain("minmax(var(--term-rail-w), 340px); gap: var(--pad-3);");
    expect(shell).toContain('.kb-termshell[data-rail="mini"] .kb-termshell__body { grid-template-columns: minmax(0, 1fr) 44px; gap: var(--pad-2); }');
  });

  it("the terminal panel, the paddings and the root text size", () => {
    expect(css("./terminal.css")).toContain("border: 1px solid var(--rule); border-radius: var(--radius-md); padding: var(--pad-2) var(--pad-2) 0;");
    const tokens = css("../styles/tokens.css");
    expect(tokens).toContain("--pad-2: calc(8px * var(--density));");
    expect(tokens).toContain("--pad-3: calc(16px * var(--density));");
    const ui = css("../../../ui/src/tokens.css");
    expect(ui).toMatch(/:root \{[^}]*--fs-md: 14px;/);
  });
});
