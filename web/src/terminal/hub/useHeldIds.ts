// HUBSWITCH — the ids of the terminals this browser tab keeps alive, in the
// order they were opened. The pool's list also changes when a terminal parks or
// falls asleep; the ids do not, so this array keeps its identity then and the
// grouping built on it is not computed again.

import { useMemo } from "react";
import { useOpenTerminals } from "../useOpenTerminals";

export function useHeldIds(): readonly string[] {
  // A terminal id holds no space (TERM_ID_RE), so the joined string is as good as the list.
  const key = useOpenTerminals()
    .map((t) => t.id)
    .join(" ");
  return useMemo(() => (key === "" ? [] : key.split(" ")), [key]);
}
