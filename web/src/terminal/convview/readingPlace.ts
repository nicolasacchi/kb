// Where a reader is in the turn list, in terms that survive a new layout: the element at the list's top
// edge, named by its path inside its turn, and how much of it lies above the edge. A pixel offset
// means nothing once the text size or the column's width has changed; the element is still the same.
// A turn, not its exchange: an agent's run of hundreds of turns under one prompt is one exchange, and
// its start (the first turn loaded so far) moves with every window of older turns.

export interface ReadingPlace {
  /** The turn's id (`data-turn`). */
  key: string;
  /** Child indexes from the turn down to the element at the edge. */
  path: readonly number[];
  /** The share (0 to 1) of that element's height that lies above the edge. */
  above: number;
  /** Px between the edge and the element when it starts below the edge. */
  gap: number;
}

/** The reading place as the view remembers it, by the exchange it is in and the turn in it. */
export interface ConvPlace extends Omit<ReadingPlace, "key"> {
  /** The first turn of the exchange, and that turn's ordinal. */
  turnId: string;
  ordinal: number;
  /** The turn at the edge. Absent: `path` starts at the exchange, so its first index picks the turn. */
  at?: string;
}

/** The turn head (time and copy) is laid over the text: it is never what is being read. */
const OVERLAID = "kb-convview__turnhead";

const turnsIn = (list: HTMLElement): NodeListOf<HTMLElement> => list.querySelectorAll<HTMLElement>("[data-turn]");

/** The place at the top edge of `list`; null when nothing is laid out there. */
export function readPlace(list: HTMLElement): ReadingPlace | null {
  const top = list.getBoundingClientRect().top;
  for (const turn of turnsIn(list)) {
    let box = turn.getBoundingClientRect();
    if (box.bottom <= top) continue;
    const path: number[] = [];
    let at: Element = turn;
    while (box.top < top) {
      let next: Element | null = null;
      for (let i = 0; i < at.children.length; i += 1) {
        const child = at.children[i];
        if (child.classList.contains(OVERLAID)) continue;
        const b = child.getBoundingClientRect();
        if (b.height <= 0 || b.bottom <= top) continue;
        path.push(i);
        next = child;
        box = b;
        break;
      }
      if (!next) break;
      at = next;
    }
    return {
      key: turn.dataset.turn ?? "",
      path,
      above: box.top < top && box.height > 0 ? (top - box.top) / box.height : 0,
      gap: Math.max(0, box.top - top),
    };
  }
  return null;
}

/** The turns from the one at the top edge to the first one past the bottom edge, each with its distance from the top edge. */
export function edgeTurns(list: HTMLElement): Array<{ key: string; top: number }> {
  const edge = list.getBoundingClientRect();
  const out: Array<{ key: string; top: number }> = [];
  for (const turn of turnsIn(list)) {
    const box = turn.getBoundingClientRect();
    if (box.bottom <= edge.top) continue;
    out.push({ key: turn.dataset.turn ?? "", top: box.top - edge.top });
    if (box.top >= edge.bottom) break;
  }
  return out;
}

/** How far `list` must scroll to put `place` back at its edge; null when its turn is not in the DOM. */
export function placeDelta(list: HTMLElement, place: ReadingPlace): number | null {
  let at: Element | undefined;
  for (const turn of turnsIn(list)) {
    if (turn.dataset.turn !== place.key) continue;
    at = turn;
    break;
  }
  if (!at) return null;
  let whole = true;
  for (const i of place.path) {
    const child: Element | undefined = at.children[i];
    if (!child) {
      whole = false;
      break;
    }
    at = child;
  }
  const box = at.getBoundingClientRect();
  return box.top - list.getBoundingClientRect().top + (whole ? place.above * box.height - place.gap : 0);
}
