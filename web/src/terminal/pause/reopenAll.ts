// "Reopen all" after a restart of the machine: every terminal that ran comes back, one after the other (they all
// start a program that reads its files, on a machine that has just come up).
//
// It is kept outside the page that has the button: whoever opens the first terminal that is back must not stop the
// rest. In memory for this page load; the daemon's list says what is still missing.

import type { QueryClient } from "@tanstack/react-query";
import { useSyncExternalStore } from "react";
import { toast } from "../../lib/toast";
import { pauseCopy } from "./pauseCopy";
import { resumeFailureText, runResume } from "./usePause";

export interface Reopening {
  done: number;
  total: number;
}

let state: Reopening | null = null;
const readers = new Set<() => void>();

function set(next: Reopening | null): void {
  state = next;
  for (const reader of [...readers]) reader();
}

function subscribe(reader: () => void): () => void {
  readers.add(reader);
  return () => {
    readers.delete(reader);
  };
}

const read = (): Reopening | null => state;

/** What is being reopened, null when nothing is. */
export function useReopening(): Reopening | null {
  return useSyncExternalStore(subscribe, read, read);
}

/** Resume `ids` in their order and say how it went. A second call while one runs does nothing. Never rejects. */
export async function reopenAll(qc: QueryClient, ids: readonly string[]): Promise<void> {
  if (state !== null || ids.length === 0) return;
  const total = ids.length;
  let ok = 0;
  let why = "";
  for (const [done, id] of ids.entries()) {
    set({ done, total });
    const r = await runResume(qc, id);
    // Null: another control is resuming it at this moment.
    if (r === null || r.ok) ok += 1;
    else if (why === "") why = resumeFailureText(r.error);
  }
  set(null);
  if (ok === total) toast.ok(pauseCopy.reopened(total));
  else toast.err(pauseCopy.reopenedPartly(ok, total, why));
}
