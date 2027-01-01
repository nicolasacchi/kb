// The room rule as a table: window width, text size, what the operator chose, what is shown.
import { describe, expect, it } from "vitest";
import {
  PANE_DIVIDER_PX,
  PANE_MIN_COLS,
  ROOM_COLS,
  ROOM_START,
  chooseColumn,
  choosePanel,
  decideRoom,
  holdsPanes,
  minPanePx,
  paneCols,
  type Room,
  type RoomInput,
  type SideMode,
} from "./paneRoom";
import { COL_LARGE, COL_MEDIUM, COL_SMALL, maxColumn, sizeName } from "./hub/columnLevels";

const LOOK = { font: 14, advance: null, dpr: 1, density: 1, renderer: "webgl" as const };
type Size = "small" | "medium" | "large";
const PX: Record<Size, number> = { small: COL_SMALL, medium: COL_MEDIUM, large: COL_LARGE };
const at = (width: number, left: Size | number = "large", right: SideMode = "open", over: Partial<RoomInput> = {}): RoomInput => ({
  ...LOOK,
  width,
  panes: 1,
  chosen: { left: typeof left === "number" ? left : PX[left], right },
  typing: { left: false, right: false },
  ...over,
});
/** The columns with the page like this. */
const cols = (now: Parameters<typeof paneCols>[0], left: Size, right: SideMode): number => paneCols(now, PX[left], right);
/** What the column is wide when the page is drawn. */
const wide = (room: Room, now: RoomInput): number => room.left ?? now.chosen.left;
/** What is shown, "left/right". */
const shown = (room: Room, now: RoomInput): string => `${sizeName(wide(room, now)) || wide(room, now)}/${room.right ? "mini" : now.chosen.right}`;
const fresh = (now: RoomInput): string => shown(decideRoom(ROOM_START, now, false), now);

describe("paneCols: the columns beside the sides, as the browser lays them out", () => {
  // At text size 14, scale factor 1: small, medium and large, with the right panel open and as its mini strip.
  it.each<[number, number[], number[]]>([
    [1000, [66, 54, 45], [103, 91, 82]],
    [1100, [78, 67, 57], [115, 104, 94]],
    [1280, [101, 89, 80], [138, 126, 117]],
    [1440, [121, 109, 100], [158, 146, 137]],
  ])("%i px: open %j, mini %j", (width, open, mini) => {
    const sizes = ["small", "medium", "large"] as const;
    expect(sizes.map((size) => cols(at(width), size, "open"))).toEqual(open);
    expect(sizes.map((size) => cols(at(width), size, "mini"))).toEqual(mini);
  });

  it("the density scales the paddings, not the panels", () => {
    expect(cols(at(1440, "large", "open", { density: 0.85 }), "large", "open")).toBe(100);
    expect(cols(at(1440, "large", "open", { density: 1.2 }), "large", "open")).toBeLessThan(cols(at(1440), "large", "open"));
  });

  it("two panes share the room, less the divider", () => {
    const one = cols(at(1000), "small", "mini");
    expect(cols(at(2000, "small", "mini", { panes: 2 }), "small", "mini")).toBeGreaterThan(one);
    expect(cols(at(1000, "small", "mini", { panes: 2 }), "small", "mini")).toBeLessThan(one / 2);
  });
});

/** What the page spends beside its panes with the column small and the right panel as its strip. */
const SIDES = 84 + 8 + 8 + 44;

describe("the width of a column, at every text size", () => {
  // Measured in a browser that rounds glyphs to whole px: [text size, glyph], and the rendered columns are as wide at scale factor 1.
  const GLYPHS: [number, number][] = [
    [9, 5], [10, 6], [11, 7], [12, 7], [13, 8], [14, 8], [15, 9], [16, 10],
    [17, 10], [18, 11], [19, 11], [20, 12], [21, 13], [22, 13], [23, 14], [24, 14],
  ];

  it.each(GLYPHS)("%i px text: columns of %i px", (font, advance) => {
    const look = { font, advance, dpr: 1, density: 1, renderer: "webgl" as const };
    // 1000 px less both sides at their smallest and the panel's own frame and scrollbar.
    expect(cols({ ...look, width: 1000, panes: 1 }, "small", "mini")).toBe(Math.floor((1000 - SIDES - 32) / advance));
    expect(minPanePx(look)).toBe(PANE_MIN_COLS * advance + 32);
    // Two panes are held exactly while each has its columns.
    const pane = (1000 - SIDES - PANE_DIVIDER_PX) / 2;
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
  it.each<[number, number, Size, SideMode, string]>([
    // width, text size, chosen left, chosen right, shown
    [1000, 14, "large", "open", "large/mini"],
    [1000, 14, "small", "open", "small/mini"],
    [1000, 14, "large", "closed", "large/closed"],
    [1000, 14, "small", "closed", "small/closed"],
    [1100, 14, "large", "open", "large/mini"],
    // 78 columns beside the open panel: it gives way here now, beside the narrower rail there was it did not.
    [1100, 14, "small", "open", "small/mini"],
    [1250, 14, "medium", "open", "medium/open"],
    [1250, 14, "large", "open", "large/mini"],
    [1280, 14, "large", "open", "large/open"],
    // The column goes to medium first, then to small.
    [983, 14, "large", "open", "medium/mini"],
    [907, 14, "large", "open", "small/mini"],
    [907, 14, "medium", "mini", "small/mini"],
    [900, 14, "large", "closed", "medium/closed"],
    [1000, 9, "large", "open", "large/mini"],
    [1100, 9, "large", "open", "large/open"],
    [1440, 24, "large", "open", "medium/mini"],
    // 80 columns can never fit: both are at their smallest, and a closed one stays closed.
    [900, 24, "large", "open", "small/mini"],
    [900, 24, "large", "closed", "small/closed"],
  ])("%i px at %i px text, chosen %s/%s: %s", (width, font, left, right, want) => {
    expect(fresh(at(width, left, right, { font }))).toBe(want);
  });

  it("shows no terminal under 80 columns while a panel could still give way", () => {
    for (const font of [9, 11, 14, 18, 24]) {
      for (let width = 861; width <= 2600; width += 13) {
        const now = at(width, "large", "open", { font });
        const room = decideRoom(ROOM_START, now, false);
        const left = wide(room, now);
        const has = paneCols(now, left, room.right ? "mini" : "open");
        if (has < ROOM_COLS) expect([width, font, left, room.right]).toEqual([width, font, COL_SMALL, true]);
        // The right panel goes first and comes back last.
        if (room.left !== null) expect(room.right).toBe(true);
      }
    }
  });

  it("a column wider than large keeps its width while there is room, and else shows one of the sizes", () => {
    expect(shown(decideRoom(ROOM_START, at(1600, 400), false), at(1600, 400))).toBe("400/open");
    expect(shown(decideRoom(ROOM_START, at(1200, 400), false), at(1200, 400))).toBe("400/mini");
    expect(shown(decideRoom(ROOM_START, at(1100, 400), false), at(1100, 400))).toBe("medium/mini");
  });

  it("and is never more than two fifths of the window, moving or not", () => {
    const now = at(1000, 420, "closed", { font: 9 });
    const room = decideRoom(ROOM_START, now, false);
    expect(room.left).toBe(maxColumn(1000));
    expect(decideRoom(room, { ...now, width: 1040 }, true).left).toBe(maxColumn(1000));
    expect(decideRoom(room, { ...now, width: 1200 }, false).left).toBeNull();
  });

  it("two terminals need the room twice", () => {
    expect(fresh(at(1600))).toBe("large/open");
    expect(fresh(at(1600, "large", "open", { panes: 2 }))).toBe("medium/mini");
    expect(fresh(at(1800, "large", "open", { panes: 2 }))).toBe("large/mini");
    expect(fresh(at(2200, "large", "open", { panes: 2 }))).toBe("large/open");
  });
});

/** The narrowest window that shows both panels open, by walking down from a wide one. */
const limit = (() => {
  let w = 1600;
  while (fresh(at(w - 1)) === "large/open") w -= 1;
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
    expect(seen).toEqual(["large/mini"]);
    expect(shown(decideRoom(room, at(limit + 200), false), at(limit + 200))).toBe("large/open");
  });

  it("answers the same object when nothing changed", () => {
    const room = decideRoom(ROOM_START, at(1100), false);
    expect(decideRoom(room, at(1101), false)).toBe(room);
  });
});

describe("decideRoom: an explicit click wins", () => {
  it("a panel opened in a narrow window stays open until the window is narrower than at the click", () => {
    const now = at(1100);
    let room = choosePanel(decideRoom(ROOM_START, now, false), "open", 1100);
    room = decideRoom(room, now, false);
    // The other side gives way for it.
    expect(shown(room, now)).toBe("small/open");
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
    room = decideRoom(choosePanel(room, "open", 1000), at(1000), false);
    room = decideRoom(chooseColumn(room, COL_LARGE, 1000), at(1000), false);
    expect(shown(room, at(1000))).toBe("large/open");
  });

  it("shrinking or closing it ends the click", () => {
    for (const mode of ["mini", "closed"] as const) {
      let room = decideRoom(choosePanel(ROOM_START, "open", 1100), at(1100), false);
      room = decideRoom(choosePanel(room, mode, 1100), at(1100, "large", mode), false);
      expect(room.pins.right, mode).toBeNull();
      // The left column has its room again.
      expect(room.left, mode).toBeNull();
    }
  });
});

describe("decideRoom: a panel the operator is typing in", () => {
  const right = { typing: { left: false, right: true } };
  const left = { typing: { left: true, right: false } };
  it.each<[number, Size, SideMode, Partial<RoomInput>, string]>([
    // The other one gives the room instead, where it can.
    [1100, "large", "open", right, "small/open"],
    [1240, "large", "open", right, "medium/open"],
    [1100, "large", "open", left, "large/mini"],
    [1000, "large", "open", left, "large/mini"],
    // Nothing else to give: the terminal stays narrow.
    [1000, "small", "open", right, "small/open"],
    [1000, "large", "closed", { ...left, font: 24 }, "large/closed"],
    [1000, "large", "open", { typing: { left: true, right: true } }, "large/open"],
  ])("%i px, chosen %s/%s, %j: %s", (width, l, r, over, want) => {
    expect(fresh(at(width, l, r, over))).toBe(want);
  });

  it("shrinks at the next decision after that, and the other side has its room back", () => {
    const room = decideRoom(ROOM_START, at(1100, "large", "open", right), false);
    expect(shown(room, at(1100))).toBe("small/open");
    expect(shown(decideRoom(room, at(1100), false), at(1100))).toBe("large/mini");
  });

  it("is no pin: it gives way to the operator's own shrink like any other", () => {
    let room = decideRoom(ROOM_START, at(1000, "large", "open", right), false);
    room = decideRoom(choosePanel(room, "mini", 1000), at(1000, "large", "mini", right), false);
    expect(room.right).toBe(false);
    expect(room.pins.right).toBeNull();
  });
});

describe("the room for two panes", () => {
  it("does not depend on what the panels show or chose", () => {
    const least = 2 * minPanePx(LOOK) + PANE_DIVIDER_PX + SIDES;
    expect(holdsPanes(least, LOOK, 2)).toBe(true);
    expect(holdsPanes(least - 2, LOOK, 2)).toBe(false);
    expect(holdsPanes(300, LOOK, 1)).toBe(true);
    for (const left of ["small", "medium", "large"] as const) {
      for (const right of ["open", "mini", "closed"] as const) {
        expect(decideRoom(ROOM_START, at(least, left, right), false).two).toBe(true);
        expect(decideRoom(ROOM_START, at(least - 2, left, right), false).two).toBe(false);
      }
    }
  });

  it("a pane at its minimum has the minimum of columns, at every text size and scale", () => {
    for (const font of [9, 14, 24]) {
      for (const dpr of [1, 1.25, 1.5, 2]) {
        const look = { font, advance: null, dpr, density: 1, renderer: "webgl" as const };
        const width = minPanePx(look) + SIDES;
        expect(cols({ ...look, width, panes: 1 }, "small", "mini"), `${font} ${dpr}`).toBe(PANE_MIN_COLS);
      }
    }
  });

  it("is lost at once and comes back at rest with columns to spare", () => {
    const least = 2 * minPanePx(LOOK) + PANE_DIVIDER_PX + SIDES;
    const one = decideRoom(ROOM_START, at(least - 2), true);
    expect(one.two).toBe(false);
    expect(decideRoom(one, at(least + 300), true).two).toBe(false);
    expect(decideRoom(one, at(least), false).two).toBe(false);
    expect(decideRoom(one, at(least + 300), false).two).toBe(true);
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
    // The column is the width it is given, with no gap after it.
    expect(hub).toContain("grid-template-columns: var(--hub-col-w, 84px) minmax(0, 1fr); align-items: start; min-width: 0; }");
    expect(hub).toContain('.kb-hubframe:not([data-phone="1"]) .kb-termshell { padding-right: var(--pad-2); padding-left: 0; }');
    expect(hub).toContain('.kb-termshell[data-rail="open"] .kb-termshell__body { gap: var(--pad-2); }');
    const shell = css("./termShell.css");
    expect(shell).toContain("minmax(var(--term-rail-w), 340px);");
    expect(shell).toContain('.kb-termshell[data-rail="mini"] .kb-termshell__body { grid-template-columns: minmax(0, 1fr) 44px; gap: var(--pad-2); }');
  });

  it("the terminal panel and the paddings", () => {
    expect(css("./terminal.css")).toContain("border: 1px solid var(--rule); border-radius: var(--radius-md); padding: var(--pad-2) var(--pad-2) 0;");
    const tokens = css("../styles/tokens.css");
    expect(tokens).toContain("--pad-2: calc(8px * var(--density));");
  });
});
