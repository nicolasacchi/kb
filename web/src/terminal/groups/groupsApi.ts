// The page's client for the named groups of terminals (server side: crates/kb-server/src/terminal/groups.rs).
//
// Reading them takes the ordinary login; making, moving, renaming and closing are terminal routes, so they
// carry the intent header like every other one. Names travel only in a JSON body: never in a URL or a log.

import { currentDaemonBase } from "../../api/base";
import type { GroupAdd } from "../../api/generated/GroupAdd";
import type { GroupChanged } from "../../api/generated/GroupChanged";
import type { GroupList } from "../../api/generated/GroupList";
import type { GroupPatch } from "../../api/generated/GroupPatch";
import type { GroupPlace } from "../../api/generated/GroupPlace";
import type { GroupTarget } from "../../api/generated/GroupTarget";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "../../api/terms";

/** The query key; the `groups.changed` SSE event invalidates it. */
export const GROUPS_KEY = ["groups"] as const;
/** The saved sessions of a group in the Worklog. Read again after a move made in this tab, never by the event. */
export const GROUP_SESSIONS_KEY = ["group-sessions"] as const;

const base = (): string => `${currentDaemonBase()}/api/groups`;

function headers(extra?: Record<string, string>): Record<string, string> {
  return { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE, ...extra };
}

/** How many terminals keep a group from being closed, when that is why it was refused. */
export class GroupBusyError extends Error {
  readonly busy: number;
  constructor(busy: number) {
    super(`${busy} terminal${busy === 1 ? " still runs or waits" : "s still run or wait"} here. End or move ${busy === 1 ? "it" : "them"} first.`);
    this.name = "GroupBusyError";
    this.busy = busy;
  }
}

/** Null: a daemon from before the groups. The page then draws nothing about them and sends none. */
export async function fetchGroups(signal?: AbortSignal): Promise<GroupList | null> {
  const res = await fetch(base(), { headers: headers(), signal });
  if (res.status === 404 || res.status === 405) return null;
  if (!res.ok) throw await termsError(res);
  const list = (await res.json().catch(() => null)) as GroupList | null;
  if (list === null || !Array.isArray(list.groups)) throw new TermsApiError(502, null, "bad groups reply");
  return list;
}

/**
 * Where one session stands; null while its place is empty, and on a daemon without groups. Under `GROUPS_KEY`, so a
 * move and `groups.changed` read it again.
 */
export async function fetchSessionGroup(sid: string, signal?: AbortSignal): Promise<GroupPlace | null> {
  const res = await fetch(`${base()}?session=${encodeURIComponent(sid)}`, { headers: headers(), signal });
  if (res.status === 404 || res.status === 405) return null;
  if (!res.ok) throw await termsError(res);
  const list = (await res.json().catch(() => null)) as GroupList | null;
  return list?.of_session ?? null;
}

async function change(url: string, method: "POST" | "PATCH", body: unknown): Promise<GroupChanged> {
  const res = await fetch(url, {
    method,
    headers: headers({ "Content-Type": "application/json" }),
    body: JSON.stringify(body),
  });
  if (!res.ok) {
    const why = (await res.clone().json().catch(() => null)) as { busy?: unknown } | null;
    if (typeof why?.busy === "number") throw new GroupBusyError(why.busy);
    throw await termsError(res);
  }
  const answer = (await res.json().catch(() => null)) as GroupChanged | null;
  if (answer === null || typeof answer.rev !== "number") throw new TermsApiError(502, null, "bad groups reply");
  return answer;
}

/** Make a group, and put `place` in it. The open one of that name when there is one. */
export const addGroup = (ask: GroupAdd): Promise<GroupChanged> => change(base(), "POST", ask);

/** Put a terminal or a session into a group; null is "by project". */
export const placeInGroup = (what: GroupTarget, group: string | null): Promise<GroupChanged> =>
  change(`${base()}/place`, "POST", { ...what, group });

export const patchGroup = (id: string, patch: GroupPatch): Promise<GroupChanged> =>
  change(`${base()}/${encodeURIComponent(id)}`, "PATCH", patch);
