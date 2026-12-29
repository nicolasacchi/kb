// ASKTODO - omp's checklist at a glance: "3 of 8 · now: <item>", from the newest todo call of the
// conversation. Pure. Each todo result carries the whole list as it stood after that call, so the
// newest one is the current list.

import type { Turn } from "../../../api/generated/Turn";

export interface Checklist {
  done: number;
  total: number;
  /** The daemon cut the list: there are more than `total`. */
  truncated: boolean;
  /** The item being worked on; null when none is marked. */
  now: string | null;
}

/**
 * The newest todo call of the session's own turns (a subagent's list is not the session's).
 * Undefined when these turns hold no todo call, so older ones may; null when the newest call
 * emptied the list.
 */
export function latestChecklist(turns: readonly Turn[]): Checklist | null | undefined {
  for (let t = turns.length - 1; t >= 0; t--) {
    const turn = turns[t];
    if (turn.sidechain) continue;
    for (let i = turn.items.length - 1; i >= 0; i--) {
      const it = turn.items[i];
      if (it.item !== "ToolCall" || it.view?.view !== "todo") continue;
      const { items, truncated } = it.view;
      // An emptied list is the current list: show nothing, not the one before it.
      if (items.length === 0) return null;
      return {
        done: items.filter((x) => x.state === "done").length,
        total: items.length,
        truncated,
        now: items.find((x) => x.state === "active")?.text ?? null,
      };
    }
  }
  return undefined;
}

/** How far back of the loaded turns a list is looked for: this many reads of this many turns. */
const OLDER_STEP = 40;
const OLDER_READS = 5;

/**
 * The newest todo call before ordinal `before`, or null. The view opens on a dozen turns and omp
 * writes one turn per model message, so during long work the call is older than what is loaded.
 */
export async function olderChecklist(before: number, read: (range: string) => Promise<readonly Turn[]>): Promise<Checklist | null> {
  let end = before;
  for (let n = 0; n < OLDER_READS && end > 0; n++) {
    const start = Math.max(0, end - OLDER_STEP);
    const found = latestChecklist(await read(`${start}..${end - 1}`));
    if (found !== undefined) return found;
    end = start;
  }
  return null;
}

export function checklistLine(c: Checklist): string {
  const count = `${c.done} of ${c.total}${c.truncated ? "+" : ""}`;
  return c.now === null ? count : `${count} · now: ${c.now}`;
}
