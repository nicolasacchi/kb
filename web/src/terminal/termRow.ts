// What a list of terminals says of one: whether it runs, and what it is called.

import type { TermRow } from "../api/terms";
import { displayName } from "./files/displayName";
import { termHarness, UNKNOWN_FACT } from "./hub/termHub";

/** It runs: its folder can be read and a file can be sent to it. */
export const isOpen = (t: TermRow): boolean => !t.pane_dead && !t.stale && t.ended === undefined;

export function termLabel(t: TermRow): string {
  const base = typeof t.cwd === "string" ? (t.cwd.split("/").filter(Boolean).pop() ?? t.cwd) : UNKNOWN_FACT;
  return `${termHarness(t)} · ${displayName(base)} (${t.id})`;
}
