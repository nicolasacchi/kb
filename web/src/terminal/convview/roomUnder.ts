// WAYS-BUTTON - where a list stands after its end was taken away, so that nothing on the screen moves. Pure.

export interface ListBox {
  /** Where the turns that are left end, from the top of the whole list, in px. */
  end: number;
  /** The height of the whole list, without room under it. */
  full: number;
  /** The height that shows. */
  height: number;
}

/**
 * `top`: where the first turn that went stood on the screen, from the top edge; null when it was not drawn. The answer
 * puts the end of what is left right there: the offset to scroll to, and the empty room under the list that lets it
 * stand there. Null: that turn was not on the screen, so there is no such place.
 */
export function roomUnder(top: number | null, box: ListBox): { top: number; room: number } | null {
  if (top === null || top < 0 || top >= box.height) return null;
  const to = Math.max(0, box.end - top);
  return { top: to, room: Math.max(0, to + box.height - box.full) };
}

/** The room a list needs that shall stand at `at` when its height is another now (a line came under it): 0 = none. */
export const roomStill = (at: number, box: Pick<ListBox, "full" | "height">): number => Math.max(0, at + box.height - box.full);
