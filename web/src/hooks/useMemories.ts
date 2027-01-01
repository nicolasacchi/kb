import { useCallback, useMemo } from "react";
import { keepPreviousData, useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  fetchMemoryCommittedIn,
  fetchMemoryGroups,
  fetchMemoryLineage,
  fetchMemoryList,
  fetchMemoryRecalledBy,
  fetchRecall,
  fetchSetAsideMemories,
  type MemoryCommittedInRow,
  type MemoryRecalledByRow,
  type MemoryScope,
  type RecallHit,
} from "../api/client";
import type { DegradedLane } from "../api/generated/DegradedLane";
import { fetchSessionMemories } from "../api/sessions";
import { RECALL_CAP } from "../lib/memoryCount";
import type { MemorySort } from "../lib/memorySort";

// TQ3: recall results live under ["memories", params]; the SSE bridge
// (api/queryClient.ts) invalidates the ["memories"] prefix on every
// memory.* event (ingested/stale/resolved/forgotten/linked/unlinked),
// on session.captured (the session lens), and on gap resync — the
// per-hook subscription lists this file used to carry are gone.

export type UseMemories = {
  hits: RecallHit[];
  /** Nothing to show yet: the first answer is still on its way. */
  loading: boolean;
  /** `hits` belong to the filter before this one; the new answer is on its way. */
  refreshing: boolean;
  error: string | null;
  refresh: () => void;
  /** How many memories the whole list holds; null for a search and a session, which come whole. */
  total: number | null;
  hasMore: boolean;
  loadingMore: boolean;
  /** Why the next page did not come. The rows before it stay. */
  moreError: string | null;
  loadMore: () => void;
  /** The corpora that did not answer, so their memories are missing. */
  missing: string[];
};

const NONE: string[] = [];

type Page = { hits: RecallHit[]; total: number | null; next: string | null; missing: string[] };

/// A corpus that answered from keywords alone is in `degraded` too, under
/// another lane: nothing of it is missing.
export function missingIn(degraded: DegradedLane[] | undefined): string[] {
  return (degraded ?? []).filter((d) => d.lane === "recall").map((d) => d.kb);
}

/// Cross-corpus memory list for the /memory view.
///
/// Three sources:
/// - **the list** (no `q`, no `sessionId`): every memory of `scope`, page by
///   page, in the daemon's `sort`.
/// - **a search** (`q`): one recall over all of them, best match first.
/// - **session lens** (`sessionId` present): /api/sessions/{sid}/memories,
///   scope+q ignored — the view shows only the memories that originated
///   in that Claude Code conversation.
/// The last two come whole and in their own order; the caller sorts them.
/// `forKb` narrows the first two to memories whose V0010 link set contains `*`
/// (global) or `forKb`. `project` narrows the first two to the memories STORED
/// in that one project's memory corpus (with `scope: "project"`). `group` leaves
/// one group of `useMemoryGroups` in the list; a search has none.
///
/// A refetch re-reads every loaded page, each with the cursor of the fresh page
/// before it, so the pages always belong to one another.
export function useMemories(
  scope: MemoryScope,
  q: string,
  sessionId: string | null,
  forKb: string | null,
  sort: MemorySort,
  project: string | null = null,
  group: string | null = null,
  enabled = true,
): UseMemories {
  const queryClient = useQueryClient();
  const query = useInfiniteQuery({
    queryKey: [
      "memories",
      {
        scope,
        q: q || undefined,
        sessionId: sessionId ?? undefined,
        forKb: forKb ?? undefined,
        project: project ?? undefined,
        group: q || sessionId ? undefined : (group ?? undefined),
        sort: q || sessionId ? undefined : sort,
      },
    ] as const,
    enabled,
    initialPageParam: null as string | null,
    getNextPageParam: (last: Page) => last.next,
    queryFn: async ({ pageParam, signal }): Promise<Page> => {
      if (sessionId) {
        const memories = await fetchSessionMemories(sessionId, signal);
        const hits = memories.map(
          (m): RecallHit => ({
            id: m.id,
            kb: m.kb,
            title: m.title,
            path: m.path,
            source_relative: m.source_relative,
            score: 0,
            salience: m.kb_salience ?? 0.5,
            pinned: false,
            // The session endpoint doesn't carry link metadata; the
            // lens renders these rows without link chips.
            global: false,
            linked_kbs: [],
            // MI-W1.3 — the session-memories endpoint carries no recall
            // ledger stats; display-only enrichment, never scoring
            // input, so the honest default is "never recalled".
            recall_count: 0,
            // CT-C5 — same reasoning: no ledger data from this endpoint.
            recall_used_count: 0,
            last_recalled_at: undefined,
            // MI-W4.2a — same reasoning: no per-week histogram from this
            // endpoint, so the row sparkline (which needs decay_k/age_days
            // anyway, also absent here) simply has nothing to show.
            recall_weekly: [],
            verdicts: m.about?.verdicts,
          }),
        );
        return { hits, total: null, next: null, missing: NONE };
      }
      if (!q) {
        const r = await fetchMemoryList(
          {
            scope,
            sort,
            project: project ?? undefined,
            forKb: forKb ?? undefined,
            group: group ?? undefined,
            cursor: pageParam,
            limit: RECALL_CAP,
          },
          signal,
        );
        return { hits: r.hits, total: r.total, next: r.next_cursor ?? null, missing: missingIn(r.degraded) };
      }
      const r = await fetchRecall(
        {
          q,
          scope,
          project: project ?? undefined,
          limit: RECALL_CAP,
          forKb: forKb ?? undefined,
          // MI-W4.2a — the /memory view is the ONE caller that wants the
          // per-week injection histogram (the row sparkline); every other
          // `fetchRecall` call site (the kb-recall hook, Cmdk, related-
          // memories panel) leaves it off.
          withWeekly: true,
          // The page shows every memory there is, as its list does.
          withSetAside: true,
        },
        signal,
      );
      return { hits: r.hits, total: null, next: null, missing: missingIn(r.degraded) };
    },
    // A filter change keeps the old rows until the new ones are here, so
    // typing never empties the page and moves everything under the list.
    placeholderData: keepPreviousData,
  });

  const refresh = useCallback(
    () => void queryClient.invalidateQueries({ queryKey: ["memories"] }),
    [queryClient],
  );

  // A row whose place changed between two pages (a new salience) can come twice.
  const hits = useMemo(() => {
    const seen = new Set<string>();
    return (query.data?.pages ?? [])
      .flatMap((p) => p.hits)
      .filter((h) => {
        const key = `${h.kb}:${h.id}`;
        return !seen.has(key) && !!seen.add(key);
      });
  }, [query.data]);
  const missing = useMemo(
    () => [...new Set((query.data?.pages ?? []).flatMap((p) => p.missing))],
    [query.data],
  );

  const { hasNextPage, isFetching, fetchNextPage, isFetchNextPageError } = query;
  const loadMore = useCallback(() => {
    if (hasNextPage && !isFetching) void fetchNextPage();
  }, [hasNextPage, isFetching, fetchNextPage]);

  const error = query.error ? String(query.error) : null;
  return {
    hits,
    loading: query.isPending,
    refreshing: query.isPlaceholderData,
    error: isFetchNextPageError ? null : error,
    refresh,
    total: query.data?.pages.at(-1)?.total ?? null,
    hasMore: hasNextPage,
    loadingMore: query.isFetchingNextPage,
    moreError: isFetchNextPageError ? error : null,
    loadMore,
    missing,
  };
}

/// The memories by project (`GET /api/memory/groups`), which the Memory page opens
/// with. Under the `["memories"]` prefix like the list.
export function useMemoryGroups(sort: MemorySort, enabled: boolean) {
  return useQuery({
    queryKey: ["memories", "groups", sort] as const,
    queryFn: ({ signal }) => fetchMemoryGroups(sort, signal),
    // Another order keeps the groups on screen until the new ones are here.
    placeholderData: keepPreviousData,
    enabled,
  });
}

/// How many lines `?view=aside` has, for its door on the Memory page. 0 until known.
export function useSetAsideCount(): number {
  const q = useQuery({
    queryKey: ["memories", "set-aside", "count"] as const,
    queryFn: ({ signal }) => fetchSetAsideMemories({ limit: 1 }, signal),
  });
  return q.data?.total ?? 0;
}

const EMPTY_RECALLED_BY: MemoryRecalledByRow[] = [];

export type UseMemoryRecalledBy = {
  rows: MemoryRecalledByRow[];
  loading: boolean;
  error: string | null;
};

/// CT-B2 — `GET /api/kb/{kb}/memories/{id}/recalled-by`'s SPA lens: every
/// session that recalled this ONE memory, for the memory-row provenance
/// modal's "Recall history" section. Nested under the SAME `["memories",
/// …]` query-key prefix `useMemories`/`useRelatedMemories` use, so the SSE
/// bridge's existing `["memories"]`-prefix invalidation (memory.* events)
/// covers it too — no new subscription wiring.
export function useMemoryRecalledBy(
  kb: string | null,
  id: string | null,
): UseMemoryRecalledBy {
  const q = useQuery({
    queryKey: ["memories", "recalled-by", kb ?? "", id ?? ""],
    enabled: !!kb && !!id,
    queryFn: ({ signal }) => fetchMemoryRecalledBy(kb as string, id as string, signal),
    staleTime: Infinity,
  });
  return {
    rows: q.data?.rows ?? EMPTY_RECALLED_BY,
    loading: q.isPending && !!kb && !!id,
    error: q.error ? String(q.error) : null,
  };
}

const EMPTY_COMMITTED_IN: MemoryCommittedInRow[] = [];

export type UseMemoryCommittedIn = {
  rows: MemoryCommittedInRow[];
  loading: boolean;
  error: string | null;
};

/// CT-F1 — `GET /api/kb/{kb}/memories/{id}/commits`'s SPA lens: every
/// commit that CITED this memory by id (a `Kb-Memory:` trailer), for the
/// dossier's exact-id section. Keyed under the SAME `["memories", …]`
/// prefix as `useMemoryRecalledBy`, so the SSE bridge's existing
/// `["memories"]`-prefix invalidation covers it — no new wiring (#23).
///
/// An empty `rows` is a NON-SIGNAL (the trailer is opt-in per repo,
/// default off); the renderer must never present it as "nothing used this
/// memory".
export function useMemoryCommittedIn(
  kb: string | null,
  id: string | null,
): UseMemoryCommittedIn {
  const q = useQuery({
    queryKey: ["memories", "committed-in", kb ?? "", id ?? ""],
    enabled: !!kb && !!id,
    queryFn: ({ signal }) => fetchMemoryCommittedIn(kb as string, id as string, signal),
    staleTime: Infinity,
  });
  return {
    rows: q.data?.rows ?? EMPTY_COMMITTED_IN,
    loading: q.isPending && !!kb && !!id,
    error: q.error ? String(q.error) : null,
  };
}

/// CT-B6 — the supersede chain of one memory
/// (`GET /api/kb/{kb}/memories/{id}/lineage`), for the Currency section of the
/// Details and its older and newer versions. Keyed under the `["memories", …]`
/// prefix, so the SSE bridge's memory.* invalidation covers a supersede landing
/// while the dialog is open.
export function useMemoryLineage(kb: string | null, id: string | null, enabled = true) {
  return useQuery({
    queryKey: ["memories", "lineage", kb ?? "", id ?? ""],
    enabled: enabled && !!kb && !!id,
    queryFn: ({ signal }) => fetchMemoryLineage(kb as string, id as string, signal),
    staleTime: Infinity,
  });
}
