// TERMUI — the peek card's screen tails: a module-level, in-memory map (never
// persisted). Screen text is terminal bytes, so it lives HERE and never in a
// TanStack Query cache. Nothing in this module starts a request by itself: a
// read happens only when a showing card asks for one. Every read is bounded:
// one that has not answered in PEEK_TIMEOUT_MS is aborted and counts as a
// failure, so no terminal's in-flight slot is ever held for good.

import { readTermScreen } from "../../api/terms";
import { screenTail } from "./screenTail";

export interface PeekEntry {
  /** The cleaned tail of the screen (see screenTail.ts); the last good one when `error` is set. */
  lines: string[];
  /** Epoch ms `lines` were read; for a terminal that never answered, when the read failed. */
  at: number;
  /** Why the latest read failed, else null. */
  error: string | null;
}

export interface LoadPeekOpts {
  /** Read even when the cached entry is fresh. */
  force?: boolean;
  now?: () => number;
  read?: typeof readTermScreen;
}

/** Terminals remembered at once; the least recently used one is dropped. */
export const PEEK_CAP = 16;
/** An entry younger than this is served without a request. */
export const PEEK_FRESH_MS = 2000;
/** A read that has not answered by then is aborted and stored as a failure. */
export const PEEK_TIMEOUT_MS = 8000;

// Insertion order is recency: a touched id is re-inserted at the end.
const entries = new Map<string, PeekEntry>();
const inflight = new Map<string, Promise<PeekEntry>>();

function store(id: string, entry: PeekEntry): void {
  entries.delete(id);
  entries.set(id, entry);
  while (entries.size > PEEK_CAP) {
    const oldest = entries.keys().next();
    if (oldest.done) break;
    entries.delete(oldest.value);
  }
}

/** `read(id)` with its own abort signal; rejects at the timeout even when the reader ignores the signal. */
function readBounded(read: typeof readTermScreen, id: string): Promise<{ text: string; truncated: boolean }> {
  const ctrl = new AbortController();
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      ctrl.abort();
      reject(new Error("The read timed out"));
    }, PEEK_TIMEOUT_MS);
    void read(id, ctrl.signal)
      .then(resolve, reject)
      .finally(() => clearTimeout(timer));
  });
}

/**
 * The screen tail of terminal `id`. Never rejects: a failed read resolves to
 * an entry with `error` set that keeps the previous lines. Concurrent calls
 * for one id share one request.
 */
export function loadPeek(id: string, opts: LoadPeekOpts = {}): Promise<PeekEntry> {
  const now = opts.now ?? Date.now;
  const cached = entries.get(id);
  if (cached !== undefined && opts.force !== true && now() - cached.at < PEEK_FRESH_MS) {
    store(id, cached);
    return Promise.resolve(cached);
  }
  const pending = inflight.get(id);
  if (pending !== undefined) return pending;
  const read = opts.read ?? readTermScreen;
  const request: Promise<PeekEntry> = readBounded(read, id)
    .then(
      (reply): PeekEntry => ({ lines: screenTail(reply.text), at: now(), error: null }),
      (err: unknown): PeekEntry => {
        const prev = entries.get(id);
        return {
          lines: prev?.lines ?? [],
          at: prev !== undefined && prev.lines.length > 0 ? prev.at : now(),
          error: err instanceof Error ? err.message : String(err),
        };
      },
    )
    .then((entry) => {
      // `__resetPeek` may have dropped this request: a late reply stores nothing.
      if (inflight.get(id) === request) {
        inflight.delete(id);
        store(id, entry);
      }
      return entry;
    });
  inflight.set(id, request);
  return request;
}

/** The entry held for `id` (any age), without a request and without touching recency. */
export function peekCached(id: string): PeekEntry | null {
  return entries.get(id) ?? null;
}

export function __resetPeek(): void {
  entries.clear();
  inflight.clear();
}
