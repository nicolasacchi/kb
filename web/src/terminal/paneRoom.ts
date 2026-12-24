// Whether the terminal has room beside its side panels. Pure: no DOM, no React,
// no storage (`usePaneRoom.ts` feeds it).
//
// The rule: while a terminal would have fewer than ROOM_COLS columns at the text
// size its grid is planned at, a side panel that is open is SHOWN as its mini
// strip, first the right panel, then the left column. It is only shrunk, never
// closed, and what the operator chose is an input here, never an output.
//
//   * Everything is computed from the window's width and the known widths of the
//     panels, never from the pane as it is laid out, so a decision cannot feed
//     back into the next one.
//   * A panel comes back only with ROOM_BACK_COLS columns to spare, and only
//     while the window's edge is at rest: during a drag a panel can shrink, once,
//     and nothing returns until the drag ends.
//   * A panel the operator opened by a click is PINNED at the window's width of
//     that moment: it stays open until the window is narrower than that. A pin
//     also ends when the operator shrinks or closes the panel.
//   * A panel the operator is typing in (a text field in it has the focus) is not
//     shrunk by the rule: the other one gives the room if it can. The next decision
//     after that shrinks it. Text that only waits there does not keep it open: it is
//     back when the panel is (`drafts.ts`).

import { FALLBACK_CELL } from "./cellProbe";
import { cellSpan, cellsThatFit, renderedCell, type CellRenderer } from "./fitWindow";

/** What a side panel shows, or what the operator chose for it. The left column is never "closed". */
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
/** `--hub-switch-w`: 18rem of the page's 14 px root size. */
const LIST_PX = 252;
/** The right panel, open: it takes the most its column allows before the pane takes the rest. */
const PANEL_PX = 340;
/** Either side's mini strip. */
const MINI_PX = 44;
/** `--pad-2` and `--pad-3` at density 1. */
const PAD_2 = 8;
const PAD_3 = 16;
/** The terminal panel's two borders. */
const BORDERS_PX = 2;
/** xterm's own scrollbar, beside the last column. */
const GUTTER_PX = 14;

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
  chosen: Readonly<Record<Side, SideMode>>;
  /** A text field in that side has the focus. */
  typing: Readonly<Record<Side, boolean>>;
}

/** The decision, and what the next one needs of it. */
export interface Room {
  /** The side is shown as its mini strip although the operator chose "open". */
  left: boolean;
  right: boolean;
  /** The window's width when the operator opened that side by a click (null: no such click holds). */
  pins: Readonly<Record<Side, number | null>>;
  /** The window can hold two panes (`holdsPanes`), with the same calm at the limit as the panels. */
  two: boolean;
}

export const ROOM_START: Room = { left: false, right: false, pins: { left: null, right: null }, two: true };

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

/** The px the page spends beside its panes with the side panels in these modes. */
function sidesPx(density: number, left: SideMode, right: SideMode): number {
  const list = left === "open";
  // The list keeps the shell's wider gutters; beside the mini rail the shell gives them back.
  const wide = PAD_3 * density;
  const tight = PAD_2 * density;
  const column = list ? LIST_PX + tight + 2 * wide : MINI_PX + tight;
  if (right === "closed") return column;
  if (right === "mini") return column + tight + MINI_PX;
  return column + (list ? wide : tight) + PANEL_PX;
}

/** The columns each of the panes has (equal halves) with the side panels in these modes. */
export function paneCols(at: Omit<RoomInput, "chosen" | "typing">, left: SideMode, right: SideMode): number {
  const pane = (at.width - sidesPx(at.density, left, right) - (at.panes - 1) * PANE_DIVIDER_PX) / at.panes;
  return cellsThatFit(pane - paneChrome(at), columnPx(at), at.dpr);
}

/** The narrowest a pane may be, in px, when the page shows more than one: PANE_MIN_COLS columns. */
export function minPanePx(look: RoomLook): number {
  return Math.ceil(cellSpan(PANE_MIN_COLS, columnPx(look), look.dpr) + paneChrome(look));
}

/**
 * The window can hold `panes` terminals side by side, each at least `minCols`
 * wide, with both side panels as mini strips. It does not depend on how the side
 * panels are now, so it and the panels' own rule never answer each other.
 */
export function holdsPanes(width: number, look: RoomLook, panes: number, minCols: number = PANE_MIN_COLS): boolean {
  return panes <= 1 || paneCols({ ...look, width, panes }, "mini", "mini") >= minCols;
}

/**
 * The next decision. `was` is the last one; `moving` says the window's edge is
 * being dragged now (a panel may shrink, none comes back). Answers `was` itself
 * when nothing changed.
 */
export function decideRoom(was: Room, now: RoomInput, moving: boolean): Room {
  const pin = (side: Side): number | null => {
    const at = was.pins[side];
    return at !== null && now.chosen[side] === "open" && now.width >= at ? at : null;
  };
  const pins = { left: pin("left"), right: pin("right") };
  /** Whether `side`, chosen open, has to give way when the page looks like this with it open. */
  const shrinks = (side: Side, left: SideMode, right: SideMode): boolean => {
    if (now.chosen[side] !== "open" || pins[side] !== null || (now.typing[side] && !was[side])) return false;
    if (was[side] && moving) return true;
    return paneCols(now, left, right) < ROOM_COLS + (was[side] ? ROOM_BACK_COLS : 0);
  };
  const right = shrinks("right", now.chosen.left, "open");
  const left = shrinks("left", "open", right ? "mini" : now.chosen.right);
  const two = holdsPanes(now.width, now, 2, was.two ? PANE_MIN_COLS : PANE_MIN_COLS + ROOM_BACK_COLS) && (was.two || !moving);
  const same = left === was.left && right === was.right && two === was.two && pins.left === was.pins.left && pins.right === was.pins.right;
  return same ? was : { left, right, pins, two };
}

/** The state after the operator chose `mode` for `side` by a click in a window this wide; `decideRoom` follows it. */
export function chooseInRoom(was: Room, side: Side, mode: SideMode, width: number): Room {
  return { ...was, [side]: false, pins: { ...was.pins, [side]: mode === "open" ? width : null } };
}
