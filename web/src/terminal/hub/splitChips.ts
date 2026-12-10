// DK-HUB - how many project chips the desktop filter row shows inline. Pure: the options in their
// display order, the active project and a cap in; the inline chips and the overflow out. The active
// project is never hidden (a filter you cannot see is a filter you cannot clear), so when it would fall
// in the overflow it takes the last inline slot and the chip it displaces moves to the menu.

/** How many project chips sit inline before the rest go behind the "+N" menu. */
export const MAX_INLINE_CHIPS = 6;

export function splitChips(
  options: readonly string[],
  activeProject: string | null,
  max: number = MAX_INLINE_CHIPS,
): { shown: string[]; more: string[] } {
  const cap = Math.max(1, Math.floor(max));
  if (options.length <= cap) return { shown: [...options], more: [] };
  const shown = options.slice(0, cap);
  if (activeProject !== null && options.includes(activeProject) && !shown.includes(activeProject)) {
    shown[cap - 1] = activeProject;
  }
  return { shown, more: options.filter((o) => !shown.includes(o)) };
}
