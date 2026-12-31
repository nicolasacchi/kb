// How wide the conversation's text is: characters per line, or the whole room. Pure. A width in characters
// keeps the same words on a line when the text size changes, and "full" stays full in any window.

export interface ConvWidth {
  /** Characters per line. Kept while `full`, so the way back from full is the width chosen before. */
  ch: number;
  full: boolean;
}

/** The width that reads well: the one of a reader who never chose. */
export const READING_CH = 100;
export const MIN_CH = 60;
export const MAX_CH = 1000;
/** Under this many characters of room there is nothing to choose, and no edge. */
export const EDGES_FROM_CH = MIN_CH + 8;
/** One press of an arrow key. */
export const KEY_STEP_CH = 4;
/** A drag this close to the reading width or to the full one stops there: px of the column, twice the pointer's. */
export const SNAP_PX = 24;
/** A press that moves less than this is not a drag: it chooses nothing. */
export const DRAG_PX = 3;

export const READING: ConvWidth = { ch: READING_CH, full: false };

export const sameWidth = (a: ConvWidth, b: ConvWidth): boolean => a.full === b.full && a.ch === b.ch;

/** `--kbcv-col`. More than the room is the room: the column has a `max-width`. */
export const widthCss = (w: ConvWidth): string => (w.full ? "100cqi" : `${w.ch}ch`);

/** The characters per line that show in a room of `room`. */
export const shownCh = (w: ConvWidth, room: number): number => (w.full ? room : Math.min(w.ch, room));

/**
 * What the bar's button gives: the full width, or from a text that fills the room the shorter lines. Those are the
 * width chosen before, or the reading width where the chosen one fills this room too. null = it would change nothing.
 */
export function otherWidth(w: ConvWidth, room: number): ConvWidth | null {
  if (!w.full && w.ch < room) return { ch: w.ch, full: true };
  const near = room - 2 * KEY_STEP_CH;
  const ch = w.ch > near && READING_CH < room ? Math.min(w.ch, READING_CH) : w.ch;
  return ch < room ? { ch, full: false } : null;
}

/** Where a drag to `raw` characters leaves the column. `snap`: `SNAP_PX` in characters. */
export function draggedWidth(raw: number, at: { room: number; snap: number; kept: number }): ConvWidth {
  if (raw >= at.room - at.snap) return { ch: at.kept, full: true };
  if (Math.abs(raw - READING_CH) <= at.snap) return READING;
  return { ch: Math.round(Math.max(MIN_CH, raw) * 10) / 10, full: false };
}

/** Where a key on the edge leaves it; null = not a key of the edge. A step stops at the reading width. */
export function widthForKey(key: string, w: ConvWidth, room: number): ConvWidth | null {
  if (key === "Home") return { ch: MIN_CH, full: false };
  if (key === "End") return { ch: w.ch, full: true };
  if (key !== "ArrowRight" && key !== "ArrowLeft") return null;
  const from = Math.round(shownCh(w, room));
  const to = from + (key === "ArrowRight" ? KEY_STEP_CH : -KEY_STEP_CH);
  if (to >= room) return { ch: w.ch, full: true };
  if ((from - READING_CH) * (to - READING_CH) < 0) return READING;
  return { ch: Math.max(MIN_CH, to), full: false };
}
