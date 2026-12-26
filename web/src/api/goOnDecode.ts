// The edge decoder for `go_on` of a terminal's row (`terminal/go_on.rs`). Apart from `terms.ts` like `pauseDecode.ts`.

import { isRecord, num, oneOf } from "./decode";
import type { TermGoOn } from "./generated/TermGoOn";
import type { TermStop } from "./generated/TermStop";
import type { TermStopWhy } from "./generated/TermStopWhy";

const WHYS: readonly TermStopWhy[] = ["limit", "server", "other"];

function decodeStop(raw: unknown): TermStop | null {
  if (!isRecord(raw)) return null;
  const why = oneOf(raw.why, WHYS);
  const at = num(raw.at_unix);
  if (why === null || at === null) return null;
  const stop: TermStop = { why, at_unix: at, tries: num(raw.tries) ?? 0 };
  const until = num(raw.until_unix);
  const next = num(raw.next_unix);
  if (until !== null) stop.until_unix = until;
  if (next !== null) stop.next_unix = next;
  return stop;
}

/** Null when there is none. A stop this build cannot read is left out. */
export function decodeGoOn(raw: unknown): TermGoOn | null {
  if (!isRecord(raw) || typeof raw.on !== "boolean") return null;
  const stop = decodeStop(raw.stop);
  return stop === null ? { on: raw.on } : { on: raw.on, stop };
}
