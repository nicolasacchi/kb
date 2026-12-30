// HUBSWITCH — keyboard focus stays with a terminal when the column is
// regrouped. Two things rebuild the row or mark that has focus in another
// group, and focus would then fall to the page body:
//
// - a terminal switch made from inside the column ("This project" is the open
//   terminal's project). Focus is put on the open terminal's row or mark
//   (`aria-current="page"`).
// - a change of the groups alone: the terminal just opened joins "Open", a held
//   one is dropped. Focus is put back on the same terminal's row or mark. One
//   that ended has no mark any more: focus is put on the button it is folded in.
//
// When focus was anywhere else (the terminal, a dialog, the page), has gone
// there meanwhile, or the focused element is still there, it is left alone. A
// switch by a mouse or pen click goes on from the row or mark into the terminal
// once that is live (`focusIntent.ts`).

import { useLayoutEffect, useRef, type RefObject } from "react";

/** The terminal of the row or mark that `el` is, or sits beside (a row's Disconnect control). */
function termOf(el: Element | null): string | null {
  if (!(el instanceof HTMLElement)) return null;
  return el.dataset.term ?? el.closest("li")?.querySelector<HTMLElement>("[data-term]")?.dataset.term ?? null;
}

/** `groups` is any value whose identity changes when the rows' groups do. */
export function useFocusAfterSwitch(ref: RefObject<HTMLElement | null>, currentId: string | null, groups: unknown): void {
  const seen = useRef({ currentId, groups });
  const want = useRef<{ switched: true } | { switched: false; id: string } | null>(null);
  // Asked while rendering the change: the column is still the one the reader's focus is in. After the
  // commit the focused row may be gone, and nothing says where focus had been.
  if (seen.current.currentId !== currentId || seen.current.groups !== groups) {
    const switched = seen.current.currentId !== currentId;
    seen.current = { currentId, groups };
    const active = document.activeElement;
    const id = termOf(active);
    if (ref.current?.contains(active) !== true) want.current = null;
    else if (switched) want.current = { switched };
    else want.current = id === null ? null : { switched, id };
  }
  useLayoutEffect(() => {
    const w = want.current;
    if (w === null) return;
    want.current = null;
    const active = document.activeElement;
    const lost = active === null || active === document.body;
    if (w.switched) {
      if (lost || ref.current?.contains(active)) ref.current?.querySelector<HTMLElement>('[aria-current="page"]')?.focus();
      return;
    }
    if (!lost) return;
    for (const el of ref.current?.querySelectorAll<HTMLElement>("[data-term]") ?? []) {
      if (el.dataset.term === w.id) return el.focus();
    }
    ref.current?.querySelector<HTMLElement>("[data-rail-ended]")?.focus();
  }, [ref, currentId, groups]);
}
