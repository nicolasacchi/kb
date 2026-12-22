// GSPA1 — the Guests board's server state.
//
// The overview rides the SSE bridge (invariant #23): `staleTime: Infinity`, and
// the one `guest.updated` arm in `api/queryClient.ts` invalidates the whole
// `["guest"]` prefix. A key's "last call" moves without any act being written
// (a call is not an event), so while the board is open the overview is also
// re-read on a slow timer; nothing outside the board ever reads it.
//
// The activity feed is the exception: its key is `["guestlog", ...]`,
// DELIBERATELY not under `["guest"]`, so the bridge never reaches it. A loaded
// page never refetches on its own: a reader looking at a row must not see it
// move. New rows are announced as a count (from the overview's `head_seq`) and
// loaded by an explicit tap (`resetQueries`, which restarts from the newest
// page instead of re-reading old cursors).

import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  fetchGuestLog,
  fetchGuestOverview,
  type GuestLogPage,
  type GuestOverview,
  type GuestUnmounted,
} from "../api/guest";

export const GUEST_KEY = ["guest"] as const;
export const GUEST_OVERVIEW_KEY = ["guest", "overview"] as const;

/** How often the open board re-reads the overview (the calls are not events). */
export const GUEST_OVERVIEW_POLL_MS = 30_000;

export type GuestStatus = "loading" | "off" | "denied" | "error" | "ready";

export interface GuestBoardData {
  status: GuestStatus;
  /** 401 or 403 when `status` is "denied". */
  deniedStatus: number | null;
  error: string | null;
  /** The mounted overview, or null while loading and for every other status. */
  overview: GuestOverview | null;
  /** The problems of a tier that is enabled but refused at boot; null when mounted. */
  unmounted: GuestUnmounted | null;
}

export function useGuest(): GuestBoardData {
  const q = useQuery({
    queryKey: GUEST_OVERVIEW_KEY,
    queryFn: ({ signal }) => fetchGuestOverview(signal),
    staleTime: Infinity,
    refetchInterval: GUEST_OVERVIEW_POLL_MS,
  });
  const data = q.data;
  let status: GuestStatus = "ready";
  let deniedStatus: number | null = null;
  if (q.isPending) status = "loading";
  else if (q.error) status = "error";
  else if (data?.kind === "off") status = "off";
  else if (data?.kind === "denied") {
    status = "denied";
    deniedStatus = data.status;
  }
  const body = data?.kind === "ok" ? data.data : null;
  return {
    status,
    deniedStatus,
    error: q.error ? String(q.error) : null,
    overview: body?.state === "mounted" ? body : null,
    unmounted: body?.state === "unmounted" ? body : null,
  };
}

/** Which feed and which filters. The cursor is not part of it: it is the page param. */
export interface GuestFeedParams {
  kind: "access" | "acts";
  grant?: string;
  verb?: string;
  /** A status class digit (access only). */
  status?: string;
}

/** The log key: the first slot is `guestlog`, NOT `guest`, so `invalidate(["guest"])` never matches it. */
export const guestLogKey = (p: GuestFeedParams) => ["guestlog", p.kind, p.grant ?? "", p.verb ?? "", p.status ?? ""] as const;

export type GuestFeedStatus = "loading" | "off" | "denied" | "error" | "ready";

export interface GuestFeed {
  status: GuestFeedStatus;
  error: string | null;
  pages: GuestLogPage[];
  hasMore: boolean;
  loadingMore: boolean;
  loadMore: () => void;
  /** Drop what is loaded and read the newest page again. */
  reload: () => void;
}

export function useGuestFeed(p: GuestFeedParams, enabled: boolean): GuestFeed {
  const key = guestLogKey(p);
  const qc = useQueryClient();
  const q = useInfiniteQuery({
    queryKey: key,
    enabled,
    initialPageParam: undefined as number | undefined,
    // Off / denied are values on a first page; later pages of a feed that loaded cannot become either.
    queryFn: ({ pageParam, signal }) => fetchGuestLog({ ...p, cursor: pageParam }, signal),
    getNextPageParam: (last) => (last.kind === "ok" && last.data.next_cursor !== null ? last.data.next_cursor : undefined),
    // Never refetched by itself; a collected feed (leaving the page) reads fresh on return.
    staleTime: Infinity,
    gcTime: 0,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  const first = q.data?.pages[0];
  let status: GuestFeedStatus = "ready";
  if (q.isPending) status = "loading";
  else if (q.error) status = "error";
  else if (first?.kind === "off") status = "off";
  else if (first?.kind === "denied") status = "denied";
  const pages: GuestLogPage[] = [];
  for (const pg of q.data?.pages ?? []) if (pg.kind === "ok") pages.push(pg.data);
  return {
    status,
    error: q.error ? String(q.error) : null,
    pages,
    hasMore: q.hasNextPage,
    loadingMore: q.isFetchingNextPage,
    loadMore: () => void q.fetchNextPage(),
    reload: () => void qc.resetQueries({ queryKey: key, exact: true }),
  };
}
