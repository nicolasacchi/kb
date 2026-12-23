// Which cached entries one daemon event can change: pure predicates over query
// keys and held data, used by the SSE bridge (queryClient.ts). Where an event
// does not carry enough to tell, a predicate answers true: a refetch too many is
// a cost, a missed one is a wrong page.

import type { SessionCard } from "./sessions";

type HeldQuery = {
  queryKey: readonly unknown[];
  state: { data?: unknown; dataUpdatedAt?: number };
};

/// A long session is captured as a chain: part 1 under the session's own id,
/// part k under `<id>-p<k>`. Hooks beat under the bare id, a capture names the
/// part, and every per-session read answers for the whole chain, so ids compare
/// by the session they belong to.
const PART_SUFFIX = /-p\d+$/;

/// True when both are ids of the same session (any part of it).
export function sameSession(a: unknown, b: unknown): boolean {
  if (typeof a !== "string" || typeof b !== "string" || !a || !b) return false;
  return a === b || a.replace(PART_SUFFIX, "") === b.replace(PART_SUFFIX, "");
}

/// A `["sessions","card",sid,…]` entry that a state change of `sid` moves: the
/// session's own card, and a card whose terminal is the one its root session
/// `sid` runs in (that lane shows the root's state).
export function cardFollowsState(q: HeldQuery, sid: string): boolean {
  if (sameSession(q.queryKey[2], sid)) return true;
  const card = q.state.data as Partial<SessionCard> | null | undefined;
  return sameSession(card?.summary?.root_session_id, sid);
}

/// How long a session's card or detail may go unread before any session's event
/// takes it along.
export const SESSION_READ_MAX_AGE_MS = 60_000;

/// Some lanes of a session's card and detail move with no event that names the
/// session: silence turns `working` into `stalled`, another session takes over
/// its terminal, an artifact it touched is read or commented. A finished session
/// has no further event of its own, so without this they would never move again.
export function sessionReadAged(q: HeldQuery): boolean {
  const at = q.state.dataUpdatedAt;
  return !!at && Date.now() - at >= SESSION_READ_MAX_AGE_MS;
}

/// A `["sessions","card",…]` entry whose slate lane is (or would become) the
/// slate `slug`. A card with no slate yet is matched by its project, which names
/// the slate its lane looks up.
export function cardNamesSlate(q: HeldQuery, slug: string): boolean {
  const card = q.state.data as Partial<SessionCard> | null | undefined;
  if (!card) return true;
  return card.slate?.slug === slug || card.summary?.project_slug === slug;
}

/// True for a `["docs", kb, params, …]` key whose `params.read` is non-empty.
export function hasReadFacet(queryKey: readonly unknown[]): boolean {
  const params = queryKey[2];
  if (!params || typeof params !== "object") return false;
  const read = (params as { read?: unknown }).read;
  return Array.isArray(read) ? read.length > 0 : !!read;
}

/// What changed in one corpus since the last refetch, gathered over a burst.
export type DocChurn = {
  ids: Set<string>;
  paths: Set<string>;
  /// An event named no artifact or no path: nothing can be ruled out.
  unnamed: boolean;
  /// Every event so far was a session transcript landing.
  transcriptsOnly: boolean;
};

export function emptyChurn(): DocChurn {
  return { ids: new Set(), paths: new Set(), unnamed: false, transcriptsOnly: true };
}

export function addChurn(
  churn: DocChurn,
  payload: Record<string, unknown>,
  transcript: boolean,
): void {
  if (typeof payload.artifact_id === "string") churn.ids.add(payload.artifact_id);
  else churn.unnamed = true;
  if (typeof payload.path === "string") churn.paths.add(payload.path);
  else churn.unnamed = true;
  if (!transcript) churn.transcriptsOnly = false;
}

/// A `[family, kb, artifactId]` entry whose artifact is among the changed ones.
export function churnNamesArtifact(churn: DocChurn, artifactId: unknown): boolean {
  return churn.unnamed || (typeof artifactId === "string" && churn.ids.has(artifactId));
}

/// Can the listing of `folder` (descendants included) hold a changed document?
/// An event path is absolute or source-relative; both contain the folder.
export function churnReachesFolder(churn: DocChurn, folder: unknown): boolean {
  if (churn.unnamed || typeof folder !== "string" || folder === "") return true;
  for (const p of churn.paths) {
    if (p.startsWith(`${folder}/`) || p.includes(`/${folder}/`)) return true;
  }
  return false;
}

type SearchReach = { scope?: unknown; kb?: unknown; category?: unknown };

/// The scope, corpus and category a `["search", …]` key asks for: the search
/// page serialises its arguments, a zero-hit probe spreads them.
function searchReach(queryKey: readonly unknown[]): SearchReach | null {
  if (queryKey[1] === "probe") {
    const filters = queryKey[6] as { category?: unknown } | null | undefined;
    return { scope: queryKey[4], kb: queryKey[5], category: filters?.category };
  }
  if (typeof queryKey[1] !== "string") return null;
  try {
    return JSON.parse(queryKey[1]) as SearchReach | null;
  } catch {
    return null;
  }
}

/// Can this search return a document changed in `kb`? A one-corpus search sees
/// only its own corpus. A fleet-wide search never returns transcripts unless it
/// asks for their category; a one-corpus search may do so by the corpus's
/// configured default, which the key does not show.
export function churnReachesSearch(
  churn: DocChurn,
  kb: string,
  queryKey: readonly unknown[],
): boolean {
  const reach = searchReach(queryKey);
  if (!reach) return true;
  if (reach.scope === "one") return !kb || typeof reach.kb !== "string" || reach.kb === kb;
  return !churn.transcriptsOnly || reach.category === "memory-session";
}

/// The `/memory` list and a memory's recall history show how often each memory
/// was injected. The session lens is a different read and carries no counts.
export function showsRecallStats(queryKey: readonly unknown[]): boolean {
  const name = queryKey[1];
  if (name === "recalled-by") return true;
  return !!name && typeof name === "object" && !(name as { sessionId?: unknown }).sessionId;
}

/// The `/memory` list seen through one session (`["memories", {sessionId}]`).
/// Without a session id in the event, every session lens matches.
export function isSessionLens(queryKey: readonly unknown[], sid: string | null): boolean {
  const name = queryKey[1];
  if (!name || typeof name !== "object") return false;
  const lens = (name as { sessionId?: unknown }).sessionId;
  return !!lens && (sid === null || sameSession(lens, sid));
}
