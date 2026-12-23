// HUBSWITCH — keyboard focus follows a terminal switch made from inside the
// switcher column. A switch regroups the column ("This project" is the open
// terminal's project), so the row or mark that had focus is often rebuilt in
// another group and focus would fall to the page body. When focus was inside
// `ref` as the open terminal changed, it is put on the open terminal's row or
// mark (`aria-current="page"`); when it was anywhere else (the terminal, a
// dialog, the page), it is left alone.

import { useLayoutEffect, useRef, type RefObject } from "react";

export function useFocusAfterSwitch(ref: RefObject<HTMLElement | null>, currentId: string | null): void {
  const seen = useRef(currentId);
  const hadFocus = useRef(false);
  // Asked while rendering the switch: the column is still the one the reader's focus is in. After the
  // commit the focused row may be gone, and nothing says where focus had been.
  if (seen.current !== currentId) {
    seen.current = currentId;
    hadFocus.current = ref.current?.contains(document.activeElement) === true;
  }
  useLayoutEffect(() => {
    if (!hadFocus.current) return;
    hadFocus.current = false;
    ref.current?.querySelector<HTMLElement>('[aria-current="page"]')?.focus();
  }, [ref, currentId]);
}
