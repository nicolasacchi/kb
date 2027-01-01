// WINDOWS: what a window of one project or group is called, and whether its group is still there. The name of a group
// comes with its terminals, or with the list of groups when it has none; until one of them says it there is no name,
// and its id is never shown for one.

import { useGroups } from "../groups/useGroups";
import type { Scope } from "./scopeHere";
import type { HubRow } from "./termHub";

export interface ScopeFacts {
  name: string | null;
  /** `open`: a project, or a group that is there. `pending`: not answered yet. `unsure`: the daemon could not say. */
  state: "open" | "closed" | "gone" | "pending" | "unsure";
}

/** `inside`: the terminals of the window (`scopeRows`). */
export function useScopeFacts(scope: Scope | null, inside: readonly HubRow[]): ScopeFacts {
  const id = scope !== null && "group" in scope ? scope.group : null;
  const groups = useGroups(id !== null);
  if (scope === null) return { name: null, state: "open" };
  if ("project" in scope) return { name: scope.project, state: "open" };
  const said = inside.find((r) => r.group === id)?.groupName ?? null;
  const open = groups.open.find((g) => g.id === id);
  if (open !== undefined || said !== null) return { name: open?.name ?? said, state: "open" };
  const closed = groups.closed.find((g) => g.id === id);
  if (closed !== undefined) return { name: closed.name, state: "closed" };
  // A daemon without groups has this one neither.
  return { name: inside.find((r) => r.placeId === id && r.placeName !== id)?.placeName ?? null, state: groups.pending ? "pending" : groups.failed ? "unsure" : "gone" };
}
