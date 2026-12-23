// GSPA2 — the Guests board's drop reads.
//
// Every key sits under `["guest", "drops", …]`, so the one `guest.updated` arm in `api/queryClient.ts` (prefix
// `["guest"]`) re-reads them, as it does the overview. What is DRAWN from them is frozen by the components, not
// here: a refresh must never reorder the rows under the operator's pointer, change the body they are reading, or
// move a button, so the Waiting rows keep their places for the visit, the open body is a copy taken when it was
// shown, and the Decided list adds its newer rows only when asked.
//
// Every read here carries the guest intent header (see `api/guest.ts`): without it the daemon leaves the
// guest-written text out. A tier that is off is a value (`off`), not an error: the board then says nothing.

import { useEffect } from "react";
import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import {
  fetchGuestDrop,
  fetchGuestDrops,
  fetchGuestOverview,
  isGuestDropId,
  type GuestDrop,
  type GuestDropDetail,
  type GuestDropsPage,
  type GuestRead,
} from "../api/guest";
import { cleanText } from "../lib/guestBoard";
import { GUEST_OVERVIEW_KEY } from "./useGuest";

export const GUEST_DROPS_KEY = ["guest", "drops"] as const;
export const GUEST_DROPS_PENDING_KEY = ["guest", "drops", "pending"] as const;
export const guestDropKey = (id: string) => ["guest", "drops", "detail", id] as const;
export const GUEST_DROPS_DECIDED_KEY = ["guest", "drops", "decided"] as const;

/** Pages of 100 are followed up to this many: the daemon holds at most `max_pending_drops` per key, far fewer. */
const PENDING_PAGES_MAX = 20;

export interface PendingDrops {
  /** Newest first, as the daemon sends them. */
  drops: GuestDrop[];
  /** False when the daemon left the guest-written text out. */
  textIncluded: boolean;
}

async function readAllPending(signal: AbortSignal): Promise<GuestRead<PendingDrops>> {
  const drops: GuestDrop[] = [];
  let textIncluded = true;
  let cursor: string | undefined;
  for (let page = 0; page < PENDING_PAGES_MAX; page++) {
    const r = await fetchGuestDrops({ state: "pending", cursor, limit: 100 }, signal);
    if (r.kind !== "ok") {
      // Off or denied on the first page is a value; on a later page the tier changed under us: a failure.
      if (page === 0) return r;
      throw new Error(r.kind === "off" ? "The guest tier is off on this daemon." : `The daemon refused to read more drops (${r.status}).`);
    }
    drops.push(...r.data.drops);
    if (page === 0) textIncluded = r.data.text_included;
    if (r.data.next_cursor === null) break;
    cursor = r.data.next_cursor;
  }
  return { kind: "ok", data: { drops, textIncluded } };
}

export type GuestPendingStatus = "loading" | "off" | "denied" | "error" | "ready";

export interface GuestPending {
  status: GuestPendingStatus;
  /** Why the first read failed (`status` is "error"); null otherwise. */
  error: string | null;
  /** Why a re-read failed while the drops already read stay on screen; null otherwise. */
  refreshError: string | null;
  drops: GuestDrop[];
  textIncluded: boolean;
  retry: () => void;
}

/** Every pending drop, oldest and newest alike (the cursor is followed). Read again on `guest.updated`, on entry and on focus. */
export function useGuestPendingDrops(enabled: boolean): GuestPending {
  const q = useQuery({
    queryKey: GUEST_DROPS_PENDING_KEY,
    enabled,
    queryFn: ({ signal }) => readAllPending(signal),
    staleTime: Infinity,
    refetchOnMount: "always",
    refetchOnWindowFocus: "always",
  });
  const data = q.data;
  let status: GuestPendingStatus = "ready";
  if (q.isPending) status = "loading";
  else if (q.error && data === undefined) status = "error";
  else if (data?.kind === "off") status = "off";
  else if (data?.kind === "denied") status = "denied";
  const body = data?.kind === "ok" ? data.data : null;
  return {
    status,
    error: q.error && data === undefined ? cleanText(String(q.error)) : null,
    refreshError: q.error && data !== undefined ? cleanText(String(q.error)) : null,
    drops: body?.drops ?? [],
    textIncluded: body?.textIncluded ?? true,
    retry: () => void q.refetch(),
  };
}

export interface GuestDropRead {
  status: "idle" | "loading" | "off" | "denied" | "error" | "ready";
  error: string | null;
  /** The newest answer for the drop (a copy of it is what the panel shows). */
  detail: GuestDropDetail | null;
  /** Read it again now; resolves to the new answer, or null when there is none. */
  reread: () => Promise<GuestDropDetail | null>;
}

/** One drop with its body and promote targets. `id` null reads nothing. The answer is not kept once the panel closes. */
export function useGuestDropDetail(id: string | null): GuestDropRead {
  const valid = id !== null && isGuestDropId(id);
  const q = useQuery({
    queryKey: guestDropKey(id ?? ""),
    enabled: valid,
    queryFn: ({ signal }) => fetchGuestDrop(id ?? "", signal),
    staleTime: Infinity,
    gcTime: 0,
    refetchOnMount: "always",
    refetchOnWindowFocus: false,
  });
  const data = q.data;
  let status: GuestDropRead["status"] = "ready";
  if (!valid) status = "idle";
  else if (q.isPending) status = "loading";
  else if (q.error && data === undefined) status = "error";
  else if (data?.kind === "off") status = "off";
  else if (data?.kind === "denied") status = "denied";
  return {
    status,
    error: q.error && data === undefined ? cleanText(String(q.error)) : null,
    detail: data?.kind === "ok" ? data.data : null,
    reread: async () => {
      const r = await q.refetch();
      return r.data?.kind === "ok" ? r.data.data : null;
    },
  };
}

export interface GuestDecidedFeed {
  status: "idle" | "loading" | "off" | "denied" | "error" | "ready";
  error: string | null;
  pageError: string | null;
  /** Every loaded drop, newest first, pending ones left out (they are on the board's Waiting block). */
  drops: GuestDrop[];
  textIncluded: boolean;
  hasMore: boolean;
  loadingMore: boolean;
  /** How many drops of every state the loaded pages hold (what "nothing decided in the newest N" counts). */
  scanned: number;
  /** True while the pages are being read to find the first decided drop (so "nothing decided" is not yet true). */
  searching: boolean;
  loadMore: () => void;
  retry: () => void;
}

/**
 * The list the daemon sends holds every state, newest first, and the pending ones are filtered out here. While the
 * pages loaded so far hold no decided drop and there is another page, the next one is loaded by itself, this many
 * times at most; after that the operator asks.
 */
export const DECIDED_AUTOLOAD_MAX = 5;

/** The drops that have been decided, newest first, by the server's cursor. Nothing is read until `enabled`. */
export function useGuestDecidedDrops(enabled: boolean): GuestDecidedFeed {
  const q = useInfiniteQuery({
    queryKey: GUEST_DROPS_DECIDED_KEY,
    enabled,
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ pageParam, signal }) => {
      const r = await fetchGuestDrops({ cursor: pageParam, limit: 50 }, signal);
      if (pageParam !== undefined && r.kind !== "ok") {
        throw new Error(r.kind === "off" ? "The guest tier is off on this daemon." : `The daemon refused to read the next page (${r.status}).`);
      }
      return r;
    },
    getNextPageParam: (last) => (last.kind === "ok" && last.data.next_cursor !== null ? last.data.next_cursor : undefined),
    staleTime: Infinity,
    gcTime: 0,
    refetchOnWindowFocus: false,
  });
  const first = q.data?.pages[0];
  let status: GuestDecidedFeed["status"] = "ready";
  if (!enabled) status = "idle";
  else if (q.isPending) status = "loading";
  else if (q.error && q.data === undefined) status = "error";
  else if (first?.kind === "off") status = "off";
  else if (first?.kind === "denied") status = "denied";
  const pages: GuestDropsPage[] = [];
  for (const pg of q.data?.pages ?? []) if (pg.kind === "ok") pages.push(pg.data);
  const all = pages.flatMap((p) => p.drops);
  const decided = all.filter((d) => d.state !== "pending");
  const loaded = q.data?.pages.length ?? 0;
  const wantMore =
    enabled && status === "ready" && !q.error && decided.length === 0 && q.hasNextPage && !q.isFetching && loaded < 1 + DECIDED_AUTOLOAD_MAX;
  const { fetchNextPage } = q;
  useEffect(() => {
    if (wantMore) void fetchNextPage();
  }, [wantMore, loaded, fetchNextPage]);
  return {
    status,
    error: q.error && q.data === undefined ? cleanText(String(q.error)) : null,
    pageError: q.error && q.data !== undefined ? cleanText(q.error.message) : null,
    drops: decided,
    textIncluded: pages[0]?.text_included ?? true,
    hasMore: q.hasNextPage,
    loadingMore: q.isFetchingNextPage,
    scanned: all.length,
    searching: wantMore || (q.isFetchingNextPage && decided.length === 0),
    loadMore: () => void q.fetchNextPage(),
    retry: () => void (q.data === undefined ? q.refetch() : q.fetchNextPage()),
  };
}

/**
 * How many drops wait, from the overview the board already reads (`pending_drops`: a number, never a title). It
 * shares the board's query key, so the board and its doors never disagree. Nothing is requested unless `enabled`.
 * `null` until known, and for every refusal.
 */
export function useGuestPendingCount(enabled: boolean): number | null {
  const q = useQuery({
    queryKey: GUEST_OVERVIEW_KEY,
    enabled,
    queryFn: ({ signal }) => fetchGuestOverview(signal),
    staleTime: Infinity,
  });
  const d = q.data;
  return d?.kind === "ok" && d.data.state === "mounted" ? d.data.pending_drops : null;
}
