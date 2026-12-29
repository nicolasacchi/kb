// TERMPERF — a connection ticket minted BEFORE the panel that will spend it
// mounts (the operator is about to switch terminals), so the panel's first
// connect does not wait for the mint round trip.
//
// A ticket is single-use and short-lived (about 30 s), so:
//   * one entry per terminal id, and a take REMOVES it: a stashed ticket is
//     handed out at most once;
//   * an entry is handed out only while the ticket has at least SAFETY_S of
//     life left (half its life when the operator set a short one, or it would
//     be asked for and never used). Its age is counted from the moment the
//     request STARTED (the server cannot have minted it earlier), so the
//     estimate never flatters the ticket;
//   * at most MAX_IDS terminals are held; the oldest entry is dropped;
//   * a mint that fails clears its own entry, and whoever had taken it mints
//     again (`mintOrTake`): a pre-mint can never make a connect fail that a
//     plain mint would have passed.
// A terminal that is opening asks the same way while its fonts load
// (`mintAhead`). There a refusal of the early request is the connection's
// answer, so a daemon that says no is not asked twice. Any other failure (no
// network, a restarting daemon) mints again, as above.
// No terminal bytes pass through here and no socket is opened: this only
// moves the one `POST /api/terms/{id}/ticket` earlier.

import { mintTicket, TermsApiError, type TicketResult } from "../api/terms";

const MAX_IDS = 8;
/** A ticket is never trusted for longer than this, whatever `expires_in` says (seconds). */
const TTL_CAP_S = 30;
/** Life a ticket must still have when it is handed out (seconds). */
const SAFETY_S = 10;
/** A request still in flight is handed out only this long after it started (ms). */
const IN_FLIGHT_MS = 15_000;

interface Entry {
  promise: Promise<TicketResult>;
  startedAt: number;
  /** The reply's `expires_in` (seconds); null while the request is in flight. */
  expiresIn: number | null;
  failed: boolean;
}

// Insertion order is age order: the first key is the oldest entry.
const stash = new Map<string, Entry>();

function usable(entry: Entry, at: number): boolean {
  const age = at - entry.startedAt;
  if (entry.expiresIn === null) return age < IN_FLIGHT_MS;
  // A reply without a usable `expires_in` compares false: never handed out.
  const life = Math.min(entry.expiresIn, TTL_CAP_S);
  return age < (life - Math.min(SAFETY_S, life / 2)) * 1000;
}

/** The daemon (or the sign-in in front of it) said no. A full ticket table (429) passes, so it is not a no. */
function isRefusal(e: unknown): boolean {
  return e instanceof TermsApiError && e.status >= 400 && e.status < 500 && e.status !== 429;
}

/**
 * Start minting a ticket for `termId` unless a usable one is already stashed or
 * in flight. Never throws; a failed mint just clears its entry.
 */
export function premintTicket(termId: string): void {
  const at = Date.now();
  const held = stash.get(termId);
  if (held && usable(held, at)) return;
  // Re-inserted below as the newest entry.
  stash.delete(termId);
  if (stash.size >= MAX_IDS) {
    const oldest = stash.keys().next();
    if (!oldest.done) stash.delete(oldest.value);
  }
  const entry: Entry = { promise: mintTicket(termId), startedAt: at, expiresIn: null, failed: false };
  stash.set(termId, entry);
  entry.promise.then(
    (result) => {
      entry.expiresIn = result.expires_in;
    },
    () => {
      entry.failed = true;
      if (stash.get(termId) === entry) stash.delete(termId);
    },
  );
}

/**
 * The stashed ticket for `termId`, removed from the stash, or null when there
 * is none that is still safe to spend (the caller then mints normally). The
 * promise may reject: see `mintOrTake`.
 */
export function takeTicket(termId: string, now: () => number = Date.now): Promise<TicketResult> | null {
  const entry = stash.get(termId);
  if (!entry) return null;
  stash.delete(termId);
  return usable(entry, now()) ? entry.promise : null;
}

/**
 * A ticket for `termId`: the stashed one when it is usable, else a new mint. A
 * stashed mint that failed is replaced by a new mint, so the caller sees
 * exactly the errors a plain `mintTicket` would give.
 */
export async function mintOrTake(termId: string, signal?: AbortSignal): Promise<TicketResult> {
  const stashed = takeTicket(termId);
  if (stashed) {
    try {
      return await stashed;
    } catch {
      // Fall through: the caller's own mint decides.
    }
  }
  return mintTicket(termId, signal);
}

/**
 * The mint of a terminal that is opening now: its first ticket is asked for at
 * once (or is the one a press asked for), and the first call of the returned
 * function spends it. A refusal is that call's answer. Later calls, and a first
 * one whose ticket is too old or whose request failed for another reason, mint
 * as `mintOrTake` does. A terminal that is left before its first call leaves
 * the ticket in the stash for the next one.
 */
export function mintAhead(termId: string): (signal?: AbortSignal) => Promise<TicketResult> {
  premintTicket(termId);
  let ahead = stash.get(termId);
  return async (signal) => {
    const entry = ahead;
    ahead = undefined;
    let early: Promise<TicketResult> | null = null;
    if (entry?.failed) early = entry.promise;
    else if (entry !== undefined && stash.get(termId) === entry) early = takeTicket(termId);
    if (early !== null) {
      try {
        return await early;
      } catch (e) {
        if (isRefusal(e)) throw e;
      }
    }
    return mintOrTake(termId, signal);
  };
}

/** Test seam: forget every stashed ticket. */
export function __resetTicketStash(): void {
  stash.clear();
}
