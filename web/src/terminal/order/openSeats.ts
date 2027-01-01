// "Open" in the phone's sheet lists the terminals this tab holds in the order they were opened. One started again is a new
// terminal, opened last: it sits where the one it goes on from sat. In memory only, as what is open is.

import type { HubRow } from "../hub/termHub";

const seats = new Map<string, number>();
let next = 0;

/** `rows` in opening order. The input itself with a daemon that does not say which terminal goes on from which. */
export function bySeat(rows: HubRow[]): HubRow[] {
  if (!rows.some((r) => r.term.order_id !== undefined)) return rows;
  const seat = new Map<HubRow, number>();
  for (const r of rows) {
    const term = `t:${r.term.id}`;
    const chain = r.term.order_id === undefined ? term : `c:${r.term.order_id}`;
    const at = seats.get(chain) ?? seats.get(term) ?? next++;
    seats.set(chain, at);
    // A terminal is new to the daemon for a moment; then it has a chain.
    seats.set(term, at);
    seat.set(r, at);
  }
  return [...rows].sort((a, b) => (seat.get(a) ?? 0) - (seat.get(b) ?? 0));
}

export function resetSeatsForTest(): void {
  seats.clear();
  next = 0;
}
