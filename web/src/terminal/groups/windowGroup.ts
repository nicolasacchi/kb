// WINDOWS: what is started in the window of a named group stands in that group. A session that goes on keeps its place:
// it joins only when it never had one. "By project" chosen by the operator is a place too, and so is one that could
// not be read, since a guess here would move the session.

import type { QueryClient } from "@tanstack/react-query";
import { GROUPS_KEY, fetchGroups, fetchSessionGroup } from "./groupsApi";

/** Where one session stands, for `useQuery` and for a read before a start; null while it has no place. */
export const sessionPlaceQuery = (sid: string) => ({
  queryKey: [...GROUPS_KEY, "of", sid] as const,
  queryFn: ({ signal }: { signal?: AbortSignal }) => fetchSessionGroup(sid, signal),
  staleTime: 30_000,
});

/** The group of the window, when it is open and what starts joins it. `sid`: the session that goes on. */
export async function joinsWindow(qc: QueryClient, group: string, sid?: string): Promise<{ id: string; name: string } | null> {
  try {
    if (sid !== undefined && (await qc.fetchQuery(sessionPlaceQuery(sid))) !== null) return null;
    const list = await qc.fetchQuery({ queryKey: GROUPS_KEY, queryFn: ({ signal }) => fetchGroups(signal), staleTime: Infinity });
    const it = list?.groups.find((g) => g.id === group && g.closed_unix === undefined);
    return it === undefined ? null : { id: it.id, name: it.name };
  } catch {
    return null;
  }
}
