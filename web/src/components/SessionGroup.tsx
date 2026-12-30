// The named group of one session, for its page: said beside its project as the way to the group, and changed with
// "Move to group" from "...". A daemon without groups gives nothing, so nothing is drawn.

import { useState, type ReactElement, type ReactNode } from "react";
import { Link } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import type { MoreRow } from "@kb/ui/MoreSheet";
import type { GroupPlace } from "../api/generated/GroupPlace";
import { sessionsUrl } from "../lib/sessionsUrl";
import { MOVE_LABEL, MoveToGroup } from "../terminal/groups/MoveToGroup";
import { GROUPS_KEY, fetchSessionGroup } from "../terminal/groups/groupsApi";
import { useGroups } from "../terminal/groups/useGroups";

export interface SessionGroupState {
  /** Beside the project; null while the session is in no group. */
  fact: ReactNode;
  /** The row of "..."; null where the session cannot be moved from here. */
  row: MoreRow | null;
  /** The window that row opens. */
  dialog: ReactElement | null;
}

/**
 * Where a session stands. The page calls it before it has the session's card, so that the group is there with the
 * rest of the line and does not push it later. A daemon without groups answers null.
 */
export function useSessionPlace(sid: string): GroupPlace | null | undefined {
  return useQuery({
    queryKey: [...GROUPS_KEY, "of", sid] as const,
    queryFn: ({ signal }) => fetchSessionGroup(sid, signal),
    staleTime: 30_000,
    enabled: sid !== "",
  }).data;
}

/**
 * `sid`: the session that has the place, which for a subagent is its main one. `movable`: this page may move it
 * (a caller of the terminal tier, and a main session).
 */
export function useSessionGroup(sid: string, { title, project, movable }: { title: string; project: string; movable: boolean }): SessionGroupState {
  const groups = useGroups();
  const read = useSessionPlace(sid);
  const [movingSid, setMovingSid] = useState<string | null>(null);
  const place: GroupPlace | null = read ?? null;
  const id = place?.group ?? null;
  const name = place?.name ?? null;
  const closed = id !== null && groups.closed.some((g) => g.id === id);
  const fact =
    !groups.known || id === null || name === null ? null : (
      <span data-testid="session-group">
        group{" "}
        <Link to={sessionsUrl({ group: id })}>
          <bdi>{name}</bdi>
        </Link>
        {closed ? " (closed)" : ""}
      </span>
    );
  // Not before the place is read: the window would say "by project" of a session that is in a group.
  const can = movable && groups.known && read !== undefined;
  return {
    fact,
    row: can ? { icon: <Icon.Group aria-hidden="true" />, label: MOVE_LABEL, testId: "session-move-group", onSelect: () => setMovingSid(sid) } : null,
    dialog:
      can && movingSid === sid ? (
        <MoveToGroup
          target={{ session: sid }}
          title={title}
          now={{ group: name === null ? null : id, groupName: name, groupBy: place?.by ?? null, groupHarness: place?.harness ?? null }}
          project={project}
          onClose={() => setMovingSid(null)}
        />
      ) : null,
  };
}
