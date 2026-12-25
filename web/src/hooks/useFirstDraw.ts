// Two answers that share one column: whichever came second would push the other down. The first draw waits for
// both, so the room kept for the list is replaced once, by everything.

import { useEffect, useState } from "react";

/** How long a list that is there waits for the part above it. */
export const FIRST_DRAW_WAIT_MS = 600;

/** True until the list and the part above it can be drawn together. Never true again after that. */
export function useFirstDraw(listLoading: boolean, aboveLoading: boolean): boolean {
  const [open, setOpen] = useState(false);
  const both = !listLoading && !aboveLoading;
  useEffect(() => {
    if (open || listLoading) return;
    const t = setTimeout(() => setOpen(true), both ? 0 : FIRST_DRAW_WAIT_MS);
    return () => clearTimeout(t);
  }, [open, listLoading, both]);
  return !open && !both;
}
