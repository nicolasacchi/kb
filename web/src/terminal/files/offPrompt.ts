// The files that are in a terminal but were not written on its prompt, because the agent was asking something or the
// write failed. Their rows say so until it is done. In memory: what stands on a prompt is not known after a reload.

import { useSyncExternalStore } from "react";

const off = new Map<string, ReadonlySet<string>>();
const readers = new Set<() => void>();
const NONE: ReadonlySet<string> = new Set();

function set(termId: string, next: ReadonlySet<string>): void {
  off.set(termId, next);
  for (const r of [...readers]) r();
}

/** `stored`: names in the terminal's upload folder. */
export function noteOffPrompt(termId: string, stored: readonly string[]): void {
  if (stored.length > 0) set(termId, new Set([...(off.get(termId) ?? NONE), ...stored]));
}

export function noteOnPrompt(termId: string, stored: readonly string[]): void {
  const now = off.get(termId) ?? NONE;
  const next = new Set([...now].filter((s) => !stored.includes(s)));
  if (next.size !== now.size) set(termId, next);
}

export function useOffPrompt(termId: string): ReadonlySet<string> {
  return useSyncExternalStore(
    (l) => {
      readers.add(l);
      return () => readers.delete(l);
    },
    () => off.get(termId) ?? NONE,
  );
}
