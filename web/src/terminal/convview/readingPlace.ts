// Where a reader is in the turn list, in terms that survive a new layout: the element at the list's top
// edge, named by its path inside its block, and how much of it lies above the edge. A pixel offset
// means nothing once the text size or the column's width has changed; the element is still the same.

export interface ReadingPlace {
  /** The block's key (`data-block`). */
  key: string;
  /** Child indexes from the block down to the element at the edge. */
  path: readonly number[];
  /** The share (0 to 1) of that element's height that lies above the edge. */
  above: number;
  /** Px between the edge and the element when it starts below the edge. */
  gap: number;
}

/** The turn head (time and copy) is laid over the text: it is never what is being read. */
const OVERLAID = "kb-convview__turnhead";

/** The place at the top edge of `list`; null when nothing is laid out there. */
export function readPlace(list: HTMLElement): ReadingPlace | null {
  const top = list.getBoundingClientRect().top;
  for (const block of list.querySelectorAll<HTMLElement>("[data-block]")) {
    let box = block.getBoundingClientRect();
    if (box.bottom <= top) continue;
    const path: number[] = [];
    let at: Element = block;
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
      key: block.dataset.block ?? "",
      path,
      above: box.top < top && box.height > 0 ? (top - box.top) / box.height : 0,
      gap: Math.max(0, box.top - top),
    };
  }
  return null;
}

/** How far `list` must scroll to put `place` back at its edge; null when its block is not in the DOM. */
export function placeDelta(list: HTMLElement, place: ReadingPlace): number | null {
  let at: Element | undefined;
  for (const block of list.querySelectorAll<HTMLElement>("[data-block]")) {
    if (block.dataset.block !== place.key) continue;
    at = block;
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
