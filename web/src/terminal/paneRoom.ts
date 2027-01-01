// Whether the terminal has room beside its side panels. Pure: no DOM, no React,
// no storage (`usePaneRoom.ts` feeds it).
//
// The rule: while a terminal would have fewer than ROOM_COLS columns at the text
// size its grid is planned at, the sides give way: first the right panel is SHOWN
// as its mini strip, then the left column at its medium width, then at its small
// one. Neither is ever closed, and what the operator chose is an input here, never
// an output.
//
//   * Everything is computed from the window's width and the known widths of the
//     panels, never from the pane as it is laid out, so a decision cannot feed
//     back into the next one.
//   * A panel comes back only with ROOM_BACK_COLS columns to spare, and only
//     while the window's edge is at rest: during a drag a panel can shrink, once,
//     and nothing returns until the drag ends.
//   * A panel the operator opened by a click, or a column he made wider than small,
//     is PINNED at the window's width of that moment: it stays as it is until the
//     window is narrower than that. A pin also ends when he shrinks the side.
//   * A panel the operator is typing in (a text field in it has the focus) is not
//     shrunk by the rule: the other one gives the room if it can. The next decision
//     after that shrinks it. Text that only waits there does not keep it open: it is
//     back when the panel is (`drafts.ts`).

import { FALLBACK_CELL } from "./cellProbe";
import { cellSpan, cellsThatFit, renderedCell, type CellRenderer } from "./fitWindow";
import { COL_MEDIUM, COL_SMALL, maxColumn } from "./hub/columnLevels";

/** What the right panel shows, or what the operator chose for it. The left column is a width instead. */
export type SideMode = "open" | "mini" | "closed";
export type Side = "left" | "right";

/** The columns a terminal should have: agents lay out their output for about this many. */
export const ROOM_COLS = 80;
/** The spare columns a shrunk panel waits for before it opens again. */
export const ROOM_BACK_COLS = 4;
/** The fewest columns a pane may have when the page shows more than one. */
export const PANE_MIN_COLS = 40;
/** The divider between two panes, in px. */
export const PANE_DIVIDER_PX = 8;

// The widths the style sheets give the page (`paneRoom.test.ts` holds them to the sheets).
/** The right panel, open: it takes the most its column allows before the pane takes the rest. */
const PANEL_PX = 340;
/** Its mini strip. */
const MINI_PX = 44;
/** `--pad-2` at density 1. */
const PAD_2 = 8;
/** The terminal panel's two borders. */
const BORDERS_PX = 2;
/** xterm's own scrollbar, beside the last column. */
const GUTTER_PX = 14;

/** What the operator chose: the left column's width in px, and how the right panel is shown. */
export interface Chosen {
  left: number;
  right: SideMode;
}

/** What the widths depend on besides the panels. */
export interface RoomLook {
  /** The text size the grid is planned at, in px. */
  font: number;
  /**
   * The width of one glyph at that size as the browser measures it, in CSS px (some round it to a whole px,
   * up or down); null while the terminal's font is not loaded.
   */
  advance: number | null;
  /** `devicePixelRatio`. */
  dpr: number;
  /** The `--density` factor of the paddings. */
  density: number;
  /** What draws the terminal: WebGL cuts a column to whole device px, the DOM fallback keeps the fraction. */
  renderer: CellRenderer;
}

export interface RoomInput extends RoomLook {
  /** The window's width in px. */
  width: number;
  /** The terminals side by side on the page. */
  panes: number;
  /** What the operator chose for each side. */
  chosen: Chosen;
  /** A text field in that side has the focus. */
  typing: Readonly<Record<Side, boolean>>;
}

/** The decision, and what the next one needs of it. */
export interface Room {
  /** The width the left column is shown at in place of the chosen one; null while it is as chosen. */
  left: number | null;
  /** The right panel is shown as its mini strip although the operator chose "open". */
  right: boolean;
  /** The window's width when the operator opened that side by a click (null: no such click holds). */
  pins: Readonly<Record<Side, number | null>>;
  /** The window can hold two panes (`holdsPanes`), with the same calm at the limit as the panels. */
  two: boolean;
}

export const ROOM_START: Room = { left: null, right: false, pins: { left: null, right: null }, two: true };

/**
 * The width of one column in device px, as the terminal renders it. Without a measured glyph it is the wider
 * of the font's own proportion and that rounded to a whole px: never narrower than the column will be, so a
 * terminal is never thought to have more columns than it gets.
 */
function columnPx(look: RoomLook): number {
  const plain = FALLBACK_CELL.cellW * look.font;
  const width = look.advance ?? Math.max(plain, Math.round(plain));
  return renderedCell({ width, height: look.font }, { dpr: look.dpr, renderer: look.renderer })?.w ?? width * look.dpr;
}

/** The px a pane spends around its columns. */
const paneChrome = (look: RoomLook): number => 2 * PAD_2 * look.density + BORDERS_PX + GUTTER_PX;

/** The px the page spends beside its panes with the column this wide and the right panel in this mode. */
function sidesPx(density: number, left: number, right: SideMode): number {
  // The column is the shell's left gutter too: only its right one is left, and one more between the panes and a panel.
  const pad = PAD_2 * density;
  const column = left + pad;
  if (right === "closed") return column;
  return column + pad + (right === "mini" ? MINI_PX : PANEL_PX);
}

/** The columns each of the panes has (equal halves) with the side panels in these modes. */
export function paneCols(at: Omit<RoomInput, "chosen" | "typing">, left: number, right: SideMode): number {
  const pane = (at.width - sidesPx(at.density, left, right) - (at.panes - 1) * PANE_DIVIDER_PX) / at.panes;
  return cellsThatFit(pane - paneChrome(at), columnPx(at), at.dpr);
}

/** The narrowest a pane may be, in px, when the page shows more than one: PANE_MIN_COLS columns. */
export function minPanePx(look: RoomLook): number {
  return Math.ceil(cellSpan(PANE_MIN_COLS, columnPx(look), look.dpr) + paneChrome(look));
}

/**
 * The window can hold `panes` terminals side by side, each at least `minCols`
 * wide, with the column small and the right panel as its mini strip. It does not depend on how the side
 * panels are now, so it and the panels' own rule never answer each other.
 */
export function holdsPanes(width: number, look: RoomLook, panes: number, minCols: number = PANE_MIN_COLS): boolean {
  return panes <= 1 || paneCols({ ...look, width, panes }, COL_SMALL, "mini") >= minCols;
}

/**
 * The next decision. `was` is the last one; `moving` says the window's edge is
 * being dragged now (a panel may shrink, none comes back). Answers `was` itself
 * when nothing changed.
 */
export function decideRoom(was: Room, now: RoomInput, moving: boolean): Room {
  // A narrow window has no room for a very wide column at all: that is its limit, not a side that gives way.
  const wish = Math.min(now.chosen.left, maxColumn(now.width));
  const wants = { left: now.chosen.left > COL_SMALL, right: now.chosen.right === "open" };
  const pin = (side: Side): number | null => {
    const at = was.pins[side];
    return at !== null && wants[side] && now.width >= at ? at : null;
  };
  const pins = { left: pin("left"), right: pin("right") };

  const rightGives = (): boolean => {
    if (!wants.right || pins.right !== null || (now.typing.right && !was.right)) return false;
    if (was.right && moving) return true;
    return paneCols(now, wish, "open") < ROOM_COLS + (was.right ? ROOM_BACK_COLS : 0);
  };
  const right = rightGives();

  const column = (): number => {
    const at = Math.min(wish, was.left ?? wish);
    if (pins.left !== null) return wish;
    if (now.typing.left) return at;
    // Wider than it is now only with columns to spare, and never while the window's edge moves.
    const fits = (px: number): boolean =>
      (px <= at || !moving) && paneCols(now, px, right ? "mini" : now.chosen.right) >= ROOM_COLS + (px > at ? ROOM_BACK_COLS : 0);
    const widths = [wish, at, COL_MEDIUM].filter((px) => px <= wish).sort((a, b) => b - a);
    return widths.find(fits) ?? COL_SMALL;
  };
  const px = column();
  const left = px === now.chosen.left ? null : px;

  const two = holdsPanes(now.width, now, 2, was.two ? PANE_MIN_COLS : PANE_MIN_COLS + ROOM_BACK_COLS) && (was.two || !moving);
  const same = left === was.left && right === was.right && two === was.two && pins.left === was.pins.left && pins.right === was.pins.right;
  return same ? was : { left, right, pins, two };
}

/** The state after the operator gave the column this width, in a window this wide; `decideRoom` follows it. */
export function chooseColumn(was: Room, px: number, width: number): Room {
  return { ...was, left: null, pins: { ...was.pins, left: px > COL_SMALL ? width : null } };
}

/** The same for a click on the right panel's control. */
export function choosePanel(was: Room, mode: SideMode, width: number): Room {
  return { ...was, right: false, pins: { ...was.pins, right: mode === "open" ? width : null } };
}
