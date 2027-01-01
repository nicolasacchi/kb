// RAILKNOW — one useQuery per read of the Knowledge tab (#23). A capture of the session and `session.memory_served`
// refresh what was given; `["memories"]` receives the memory.* events, `memory.verdict` and `artifact.indexed`.
// No polling, nothing read from terminal bytes.

import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { fetchKnowledgeMemories, fetchKnowledgeRecalls, findMemories, type FindScope } from "./knowledgeApi";
import { ASIDE_MAX, isGone, listAside, readMemory } from "./verdictApi";

export type SessionLane = "recalls" | "memories";

export const knowledgeKey = (lane: SessionLane, sid: string | undefined) => ["sessions", "knowledge", lane, sid] as const;
export const findKey = (q: string, scope: FindScope) => ["memories", "find", q, scope.project ?? null, scope.visibleTo ?? null, scope.here ?? null] as const;
export const memoryKey = (kb: string, id: string) => ["memories", "one", kb, id] as const;
export const ASIDE_KEY = ["memories", "aside"] as const;

export function useKnowledgeRecalls(sid: string | undefined) {
  return useQuery({
    queryKey: knowledgeKey("recalls", sid),
    enabled: !!sid,
    staleTime: Infinity,
    queryFn: ({ signal }) => fetchKnowledgeRecalls(sid as string, signal),
  });
}

export function useKnowledgeMemories(sid: string | undefined) {
  return useQuery({
    queryKey: knowledgeKey("memories", sid),
    enabled: !!sid,
    staleTime: Infinity,
    queryFn: ({ signal }) => fetchKnowledgeMemories(sid as string, signal),
  });
}

/** `scope` undefined: what to ask with is not known yet. */
export function useFindMemories(q: string, scope: FindScope | undefined) {
  return useQuery({
    queryKey: findKey(q, scope ?? {}),
    enabled: q !== "" && scope !== undefined,
    placeholderData: keepPreviousData,
    staleTime: Infinity,
    queryFn: ({ signal }) => findMemories(q, scope ?? {}, signal),
  });
}

/** One memory, whole. Asked when its row is opened. */
export function useMemoryRead(kb: string, id: string, open: boolean) {
  return useQuery({
    queryKey: memoryKey(kb, id),
    enabled: open,
    staleTime: Infinity,
    retry: (n, e) => !isGone(e) && n < 1,
    queryFn: ({ signal }) => readMemory(kb, id, signal),
  });
}

/** How many are set aside for `project`. */
export function useAsideCount(project: string | null, ready: boolean) {
  return useQuery({
    queryKey: [...ASIDE_KEY, project, "count"] as const,
    enabled: ready,
    staleTime: Infinity,
    queryFn: async ({ signal }) => (await listAside(project, 1, signal)).total,
  });
}

export function useAside(project: string | null) {
  return useQuery({
    queryKey: [...ASIDE_KEY, project, "list"] as const,
    staleTime: Infinity,
    queryFn: ({ signal }) => listAside(project, ASIDE_MAX, signal),
  });
}
