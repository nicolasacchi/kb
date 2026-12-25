// Z4 — client for GET /api/inbox (fleet-wide open-comments inbox). The
// /inbox route consumes `items`; the Header badge reads `total_open` off
// the SAME ["inbox"] query.

import { currentDaemonBase } from "./base";
import { ApiError } from "./client";
// Wire types are the generated ts-rs bindings (routes/inbox.rs is the
// source of truth; `just types` regenerates).
import type { InboxItem } from "./generated/InboxItem";
import type { InboxResponse } from "./generated/InboxResponse";

export type { InboxItem, InboxResponse };

const EMPTY: InboxResponse = { items: [], total_open: 0 };

/// The strict read: a failure throws. The inbox page and the badge use it, so
/// that a daemon that does not answer never reads as "no open comments", and
/// the last good answer stays in the cache.
export async function readInbox(
  opts: { kb?: string; limit?: number } = {},
  signal?: AbortSignal,
): Promise<InboxResponse> {
  const params = new URLSearchParams();
  if (opts.kb) params.set("kb", opts.kb);
  if (opts.limit !== undefined) params.set("limit", String(opts.limit));
  const qs = params.toString();
  const r = await fetch(`${currentDaemonBase()}/api/inbox${qs ? `?${qs}` : ""}`, {
    headers: { Accept: "application/json" },
    signal,
  });
  if (!r.ok) throw new ApiError(`${r.status} ${r.statusText}`, r.status);
  return (await r.json()) as InboxResponse;
}

/// The forgiving read for the front page, where the inbox is one column of
/// many: a failure is logged and reads as empty.
export async function fetchInbox(
  opts: { kb?: string; limit?: number } = {},
  signal?: AbortSignal,
): Promise<InboxResponse> {
  try {
    return await readInbox(opts, signal);
  } catch (e) {
    if (signal?.aborted) throw e;
    console.warn("[inbox] fetch failed", e);
    return EMPTY;
  }
}
