// W3.B — the single source of truth for every `/sessions` and session-artifact
// deep-link the SPA builds. Mirrors `galleryUrl.ts`'s #35 discipline (ONE
// builder, no ad-hoc query strings) applied to the sessions surface (R12:
// "ALL new SPA hrefs emit `?project=` from day one via `sessionsUrl.ts`").
//
// Grammar (designs/projects.md P6, synthesis-memo R12):
//
//   /sessions?view=projects|list|threads|work
//            &project=<id of a project card|project_key>
//                                                   (folder= accepted INBOUND
//                                                    as legacy — C-17 — but
//                                                    never EMITTED by this
//                                                    builder)
//            &q=&harness=&errors=&committed=&model=&from=&to=
//            &focus=<sid>
//            &substance=<csv>                      (S1 husk triage)
//
// and, on the artifact route, `?turn=<N|end>` (S5 — see `artifactTurnHref`).
//
// Empty / null / undefined axes are omitted, exactly like `galleryUrl`, so a
// bare `sessionsUrl()` is `/sessions` and the landing URL only ever carries
// the axes the caller actually set.
/// FXA4 — the `/sessions` route's scroll-restoration ephemeral params
/// (the single source of truth; `routes/sessions.tsx` imports it).
/// `tree` is deliberately ABSENT: flat vs collapsed is a different list,
/// so `tree=flat` must change the scroll key (brief A4 §4).
export const SESSIONS_SCROLL_EPHEMERAL: readonly string[] = ["focus", "follow"];

export type SessionsView = "projects" | "list" | "threads" | "work";

export type SessionsFilters = {
  view?: SessionsView;
  /// The id of a project card (a registered `[projects.*]` id, a repository's
  /// slug, or the key of a folder that has none), or a raw `project_key`,
  /// which keeps to that one folder. This builder ONLY ever emits `project=` — `folder=` is
  /// legacy-inbound-only (read by the route, never written here).
  project?: string | null;
  q?: string | null;
  /// W3.A/S1 — csv over `trivial|routine|substantive`. Order-preserved.
  substance?: string[];
  focus?: string | null;
  /// A4 — `tree=flat` shows subagent children as their own rows; the
  /// collapsed default is omitted from the URL (absent = collapsed).
  tree?: "collapsed" | "flat";
};

/// The `/sessions` URL for a given filter set. A bare `sessionsUrl()` is the
/// unfiltered default landing (`/sessions`, D3: list view, no project pin).
export function sessionsUrl(f: SessionsFilters = {}): string {
  const p = new URLSearchParams();
  if (f.view && f.view !== "list") p.set("view", f.view);
  if (f.project) p.set("project", f.project);
  if (f.q) p.set("q", f.q);
  if (f.substance && f.substance.length > 0) {
    p.set("substance", f.substance.join(","));
  }
  if (f.focus) p.set("focus", f.focus);
  if (f.tree === "flat") p.set("tree", "flat");
  const qs = p.toString();
  return qs ? `/sessions?${qs}` : "/sessions";
}

/// A4 — parse the `tree` param: only the literal `flat` selects the flat
/// list; absent and unknown values both mean collapsed (the server's own
/// default), so junk deep links degrade to the default view.
export function sessionsTreeFromSearch(
  search: string | URLSearchParams,
): "collapsed" | "flat" {
  const params =
    typeof search === "string" ? new URLSearchParams(search) : search;
  return params.get("tree") === "flat" ? "flat" : "collapsed";
}

/// `/sessions?project=<id>` — the projects-home card → project-scoped list
/// jump (P6). Kept as a named helper since it's the single most common call
/// site (every project card, every "view worklog" affordance).
export function sessionsProjectUrl(project: string, extra: SessionsFilters = {}): string {
  return sessionsUrl({ ...extra, project });
}

/// `/sessions?view=projects` — the "back to projects home" pill.
export function sessionsProjectsHomeUrl(): string {
  return sessionsUrl({ view: "projects" });
}

/// The reader → worklog deep-link (S3's SessionContextCard "worklog →"
/// action): jump straight to a session's row, focused, in its project scope
/// when known.
export function sessionsWorklogUrl(sessionId: string, project?: string | null): string {
  return sessionsUrl({ focus: sessionId, project: project ?? undefined });
}

/// `/replay/:kb/:sid` — the session-replay reader. Not part of the `/sessions`
/// query grammar (a distinct route), but kept here so every "replay →"
/// affordance (list row, context card, thread) builds it the same way.
export function replayUrl(kb: string, sessionId: string): string {
  return `/replay/${encodeURIComponent(kb)}/${encodeURIComponent(sessionId)}`;
}

/// `/sessions/:sid#t-<id>` — one turn of a session, named by the turn's own id. The address outlives a
/// re-capture, which an address into the transcript artifact need not. `null` names the session alone.
export function sessionTurnUrl(sessionId: string, turnId: string | null): string {
  const page = `/sessions/${encodeURIComponent(sessionId)}`;
  return turnId === null ? page : `${page}#${turnId}`;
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
