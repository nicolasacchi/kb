// What an agent told the operator (`kb tell`). It is on the session's live row until the session ends; here is
// when a page shows it. Pure: no React, no DOM, no clock.

import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";

// eslint-disable-next-line no-control-regex
const BREAKS_RE = /[\s\u0000-\u001f\u007f-\u009f]+/g;

export interface ToldNow {
  /** One line, as the agent wrote it: always a text node, never a link or markup. */
  readonly text: string;
  /** Unix seconds. */
  readonly at: number;
}

/**
 * The line the operator has not looked at the terminal since, or null. `lookedAt` is the last look of `looked.ts` in
 * epoch milliseconds; null: nobody ever looked, so the line is new to him.
 */
export function toldSince(live: Pick<LiveStatusRow, "told"> | null, lookedAt: number | null): ToldNow | null {
  const told = live?.told;
  if (typeof told?.text !== "string" || typeof told.at_unix !== "number" || !(told.at_unix > 0)) return null;
  const text = told.text.replace(BREAKS_RE, " ").trim();
  if (text === "" || (lookedAt !== null && told.at_unix * 1000 <= lookedAt)) return null;
  return { text, at: told.at_unix };
}

export interface ToldReading extends ToldNow {
  readonly sid: string;
  readonly termId: string;
  readonly title: string;
  readonly project: string;
}

/**
 * Which lines came since the last reading. `seen`: the newest line of each session by then; null before the first
 * reading, which is a baseline: what was told before the page opened is on the rows.
 */
export function toldStep(
  seen: ReadonlyMap<string, string> | null,
  rows: readonly ToldReading[],
): { seen: ReadonlyMap<string, string>; fresh: ToldReading[] } {
  const next = new Map(seen ?? []);
  const fresh: ToldReading[] = [];
  for (const r of rows) {
    const line = `${r.at} ${r.text}`;
    if (next.get(r.sid) === line) continue;
    next.set(r.sid, line);
    if (seen !== null) fresh.push(r);
  }
  return { seen: next, fresh };
}
