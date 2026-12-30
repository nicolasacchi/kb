// The single source of truth for every link to the Worklog and to a session's page. Same discipline as
// `galleryUrl.ts` (#35): ONE builder, no query string written by hand.
//
//   /sessions                the last 7 days, project by project
//            ?d=YYYY-MM-DD   the last day shown (today when absent)
//            &days=1         one day
//            &project=<id>   one project, by its id or its name
//            &q=             the search field filled in, and asked
//            &group=<id>     the sessions of one named group of terminals, of any day, in the place of the days
//
//   /sessions/:sid[#t-<id>]  one session, or one turn of it
//            ?agent=<id>     the turn is of this helper, whose text is only in the capture of the session
//
// and, on the artifact route, `?turn=<N|end>` (see `artifactTurnHref`).
//
// The addresses of the pages that were here before are read by `movedAddress` and by nothing else; no builder
// writes them.
import { openTermParam } from "./termId";

export type WorklogDays = 1 | 7;

export type SessionsPlace = {
  /** 7 when absent, and then not in the address. */
  days?: WorklogDays;
  /** The last day shown; leave it out for today. */
  d?: string | null;
  project?: string | null;
  q?: string | null;
  group?: string | null;
};

export function sessionsUrl(at: SessionsPlace = {}): string {
  const p = new URLSearchParams();
  if (at.days === 1) p.set("days", "1");
  if (at.d) p.set("d", at.d);
  if (at.project) p.set("project", at.project);
  if (at.q) p.set("q", at.q);
  if (at.group) p.set("group", at.group);
  const qs = p.toString();
  return qs ? `/sessions?${qs}` : "/sessions";
}

/** A folder is not a project's name, but its last part is. A project's own id has no slash in it. */
const projectOfFolder = (folder: string): string => folder.split("/").filter((x) => x !== "").pop() ?? "";

/**
 * Where an address of an earlier page leads now, or null when it is the Worklog's own: the Day page (`/day`), a
 * session in the old list (`?focus=`), its folder filter (`?folder=`) and the terminal of old notifications
 * (`?term=`, only an id that can be one). Every other parameter of the old list is left alone and means nothing.
 */
export function movedAddress(pathname: string, search: string): string | null {
  const p = new URLSearchParams(search);
  const term = openTermParam(p.get("term"));
  if (term !== null) return `/terminals/${term}`;
  const focus = p.get("focus");
  if (focus) return sessionTurnUrl(focus, null);
  const day = pathname === "/day" || pathname.startsWith("/day/");
  const folder = p.get("folder");
  if (!day && folder === null) return null;
  if (folder !== null) {
    p.delete("folder");
    const project = projectOfFolder(folder);
    if (!p.get("project") && project !== "") p.set("project", project);
  }
  if (day) p.set("days", "1");
  const qs = p.toString();
  return qs ? `/sessions?${qs}` : "/sessions";
}

/// `/replay/:kb/:sid` — the session-replay reader. Not part of the `/sessions`
/// query grammar (a distinct route), but kept here so every "replay →"
/// affordance (session page, context card, thread) builds it the same way.
export function replayUrl(kb: string, sessionId: string): string {
  return `/replay/${encodeURIComponent(kb)}/${encodeURIComponent(sessionId)}`;
}

/// `/sessions/:sid#t-<id>` — one turn of a session, named by the turn's own id. The address outlives a
/// re-capture, which an address into the transcript artifact need not. `null` names the session alone.
export function sessionTurnUrl(sessionId: string, turnId: string | null): string {
  const page = `/sessions/${encodeURIComponent(sessionId)}`;
  return turnId === null ? page : `${page}#${turnId}`;
}

/// `/sessions/:sid?agent=<id>#t-<id>` — a turn of a helper that has no page of its own (Claude Code): the page of its
/// conversation shows the message on top.
export function helperTurnUrl(sessionId: string, agent: string, turnId: string | null): string {
  return `/sessions/${encodeURIComponent(sessionId)}?agent=${encodeURIComponent(agent)}${turnId === null ? "" : `#${turnId}`}`;
}

/// The helper a `/sessions/:sid` address names; null for none.
export function helperOf(search: string): string | null {
  return new URLSearchParams(search).get("agent") || null;
}

/** Where a line stands, as either search in past conversations says it (`FoundLine`, `TermSearchPastLine`). */
export interface LinePlace {
  turn: string | null;
  /** The session whose page has the turn. */
  session_id?: string;
  /** The same in two: a later part (with `helper_agent`: the helper whose capture has it), or a helper with a session of its own. */
  part?: string;
  helper_session?: string;
  helper_agent?: string;
}

/// The one address of a line that was found in the conversation `sessionId`.
export function foundLineUrl(sessionId: string, line: LinePlace): string {
  if (line.helper_agent) return helperTurnUrl(line.session_id ?? line.part ?? sessionId, line.helper_agent, line.turn);
  return sessionTurnUrl(line.session_id ?? line.part ?? line.helper_session ?? sessionId, line.turn);
}

/// The turn id a `/sessions/:sid` hash names; null for any other hash (`#sec-…`).
export function turnOfHash(hash: string): string | null {
  return /^#(t-[A-Za-z0-9-]{1,64})$/.exec(hash)?.[1] ?? null;
}

/// S5 — `?turn=<N|end>` on the SPA artifact route
/// (`/a/:kb/*?turn=N` / `?turn=end`). Composes with `artifactHref`'s other
/// options via the `turn` field on `ArtifactHrefOpts` (see `artifactHref.ts`)
/// — this helper exists for call sites that only need the turn value itself
/// (e.g. building a raw query fragment for a non-artifactHref consumer).
export type SessionTurn = number | "end";

export function formatSessionTurn(turn: SessionTurn): string {
  return turn === "end" ? "end" : String(turn);
}
