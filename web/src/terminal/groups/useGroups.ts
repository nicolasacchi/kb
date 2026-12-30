// The `["groups"]` query. staleTime Infinity, never polls: `groups.changed` invalidates it through the shared
// bridge (api/queryClient.ts). What changes a group is in groupMoves.ts.

import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import type { NamedGroup } from "../../api/generated/NamedGroup";
import { groupsToChoose } from "./groupPlace";
import { GROUPS_KEY, fetchGroups } from "./groupsApi";

export interface Groups {
  /** The daemon has groups. Until it says so nothing about them is drawn or sent. */
  known: boolean;
  /** The open ones, in the order they are offered. */
  open: readonly NamedGroup[];
  /** The closed ones, the last closed first. */
  closed: readonly NamedGroup[];
  /** Nothing has been answered yet. */
  pending: boolean;
  /** The daemon did not answer: whether it has groups is not known. */
  failed: boolean;
}

/**
 * `read: false` takes what the page around has read already and asks for nothing: for what is there once per row,
 * and for menus, which must not grow a line while they are open.
 */
export function useGroups(read = true): Groups {
  const { data, isPending, isError } = useQuery({
    queryKey: GROUPS_KEY,
    queryFn: ({ signal }) => fetchGroups(signal),
    staleTime: Infinity,
    enabled: read,
  });
  const failed = isError && data === undefined;
  return useMemo(
    () => ({
      known: !!data,
      open: data ? groupsToChoose(data.groups) : [],
      closed: data ? data.groups.filter((g) => g.closed_unix !== undefined) : [],
      pending: isPending,
      failed,
    }),
    [data, isPending, failed],
  );
}
