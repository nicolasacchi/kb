// GSPA1 — the Guests board's server state.
//
// The overview rides the SSE bridge (invariant #23): `staleTime: Infinity`, and
// the one `guest.updated` arm in `api/queryClient.ts` invalidates the whole
// `["guest"]` prefix. A key's "last call" moves without any act being written
// (a call is not an event), so while the board is open the overview is also
// re-read on a slow timer, and again whenever the board is entered or the
// window is focused again (a timer does not run in a hidden tab, and the ages
// on screen keep advancing). A failed re-read keeps the board that was loaded
// and says so: the stop button is never removed by one bad answer. Besides the
// board, only the count of waiting drops reads the overview (`pending_drops`,
// through `useGuestPendingCount` in `useGuestDrops.ts`, for the doors and the
// `/inbox` section, and only while the tier is on); it shares this key.
//
// The activity feed's key is `["guestlog", ...]`, DELIBERATELY not under
// `["guest"]`, so no `guest.updated` event reaches it and nothing refetches it
// by itself while the operator reads: a row never moves under the reader. The
// two exceptions are the bridge's whole-cache invalidation after a gap in the
// event stream or a daemon restart (the events inside the gap are unknowable),
// and the explicit tap on "N newer" (`resetQueries`, which restarts from the
// newest page instead of re-reading old cursors).

import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  fetchGuestLog,
  fetchGuestOverview,
  type GuestLogPage,
  type GuestOverview,
  type GuestUnmounted,
} from "../api/guest";
import { cleanText } from "../lib/guestBoard";

export const GUEST_KEY = ["guest"] as const;
export const GUEST_OVERVIEW_KEY = ["guest", "overview"] as const;

/** How often the open board re-reads the overview (the calls are not events). */
export const GUEST_OVERVIEW_POLL_MS = 30_000;

export type GuestStatus = "loading" | "off" | "denied" | "error" | "ready";

export interface GuestBoardData {
  status: GuestStatus;
  /** 401 or 403 when `status` is "denied". */
  deniedStatus: number | null;
  /** Why the FIRST read failed (`status` is "error"); null otherwise. */
  error: string | null;
  /** Why the latest re-read failed while a board is on screen; null when the board is current. */
  refreshError: string | null;
  /** When the data on screen was read, in ms; 0 before the first read. */
  updatedAt: number;
  /** Read the overview again now. */
  retry: () => void;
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
    // The ages on the board advance with the clock, so an old answer must never stand: re-read on entry and on focus.
    refetchOnMount: "always",
    refetchOnWindowFocus: "always",
  });
  const data = q.data;
  let status: GuestStatus = "ready";
  let deniedStatus: number | null = null;
  // An error only replaces the board when there is no board to keep: TanStack keeps `data` through a failed re-read.
  if (q.isPending) status = "loading";
  else if (q.error && data === undefined) status = "error";
  else if (data?.kind === "off") status = "off";
  else if (data?.kind === "denied") {
    status = "denied";
    deniedStatus = data.status;
  }
  const body = data?.kind === "ok" ? data.data : null;
  return {
    status,
    deniedStatus,
    error: q.error && data === undefined ? cleanText(String(q.error)) : null,
    refreshError: q.error && data !== undefined ? cleanText(String(q.error)) : null,
    updatedAt: q.dataUpdatedAt,
    retry: () => void q.refetch(),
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
  /** Why the first page failed (`status` is "error"); null otherwise. */
  error: string | null;
  /** Why a later page failed while the rows already loaded stay on screen; null otherwise. */
  pageError: string | null;
  pages: GuestLogPage[];
  hasMore: boolean;
  loadingMore: boolean;
  loadMore: () => void;
  /** Try again what failed: the first page, or the next one. */
  retry: () => void;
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
    // Off / denied are values on a first page. On a later page they are a failure (a credential or the config
    // changed since the feed loaded): thrown, so "Older" never just vanishes and reads as the end of the log.
    queryFn: async ({ pageParam, signal }) => {
      const r = await fetchGuestLog({ ...p, cursor: pageParam }, signal);
      if (pageParam !== undefined && r.kind !== "ok") {
        throw new Error(
          r.kind === "off" ? "The guest tier is off on this daemon." : `The daemon refused to read the next page (${r.status}).`,
        );
      }
      return r;
    },
    getNextPageParam: (last) => (last.kind === "ok" && last.data.next_cursor !== null ? last.data.next_cursor : undefined),
    // Never refetched by itself (only a gap in the event stream re-reads it); a collected feed reads fresh on return.
    staleTime: Infinity,
    gcTime: 0,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  const first = q.data?.pages[0];
  let status: GuestFeedStatus = "ready";
  if (q.isPending) status = "loading";
  else if (q.error && q.data === undefined) status = "error";
  else if (first?.kind === "off") status = "off";
  else if (first?.kind === "denied") status = "denied";
  const pages: GuestLogPage[] = [];
  for (const pg of q.data?.pages ?? []) if (pg.kind === "ok") pages.push(pg.data);
  return {
    status,
    error: q.error && q.data === undefined ? cleanText(String(q.error)) : null,
    pageError: q.error && q.data !== undefined ? cleanText(q.error.message) : null,
    pages,
    hasMore: q.hasNextPage,
    loadingMore: q.isFetchingNextPage,
    loadMore: () => void q.fetchNextPage(),
    retry: () => void (q.data === undefined ? q.refetch() : q.fetchNextPage()),
    reload: () => void qc.resetQueries({ queryKey: key, exact: true }),
  };
}
