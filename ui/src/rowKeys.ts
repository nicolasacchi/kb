// Focus stepping for a long list that is ONE tab stop: the arrows, Home and End move inside it. Pure: the caller
// finds the elements and calls `focus()`.

/**
 * Where a roving key moves focus from item `index` of `count`, or null when the key is not a roving key
 * or there is nowhere to go (the ends do not wrap).
 */
export function rovingIndex(key: string, index: number, count: number): number | null {
  if (index < 0 || index >= count) return null;
  let next: number;
  switch (key) {
    case "ArrowDown":
      next = index + 1;
      break;
    case "ArrowUp":
      next = index - 1;
      break;
    case "Home":
      next = 0;
      break;
    case "End":
      next = count - 1;
      break;
    default:
      return null;
  }
  return next < 0 || next >= count || next === index ? null : next;
}

/** The one tab stop of a roving list: the item that has focus, else the current (open) one, else the first. */
export function rovingStop(ids: readonly string[], focusId: string | null, currentId: string | null): string | null {
  if (focusId !== null && ids.includes(focusId)) return focusId;
  if (currentId !== null && ids.includes(currentId)) return currentId;
  return ids[0] ?? null;
}
