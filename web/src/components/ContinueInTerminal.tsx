// HUBHOST — "Go on": the door from a session (its page, a list row) into the
// Terminals hub. Every session has it, whatever its tool, its folder and its
// age: it leads to the terminal the session runs in now ("Open terminal"), else to
// the launcher, `/terminals?launch=1&resume=<sid>`, which asks for whatever is
// missing. It is a LINK, never a launch: the operator confirms there. Shown only
// when the terminal tier is admitted.
//
// ELSEWHERE — a session that runs now, but in no terminal of kb, is not gone on
// with: that would start a second copy of it. The door then says where it runs, in
// words and with no link. Whoever wants the second copy finds it behind "..." on
// the session's page; that link alone carries `anyway`, and without it the daemon
// refuses the start.

import { createContext, useContext, useMemo, type MouseEvent, type ReactElement, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import type { LiveStatusRow } from "../api/generated/LiveStatusRow";
import type { SessionRow } from "../api/generated/SessionRow";
import type { TermRow } from "../api/terms";
import { useIdentity } from "../hooks/useArtifactHost";
import { useLiveSessions } from "../hooks/useLiveSessions";
import { focusOnOpen } from "../terminal/focusIntent";
import { busyLabel, busyPlaces, type BusyPlace } from "../terminal/hub/elsewhere";
import { resumeRefusal } from "../terminal/hub/launchResume";
import { buildHubUrl } from "../terminal/hub/termHub";
import { termsQueryOptions } from "../terminal/useTerms";

/** By session, the terminal it runs in now. */
type OpenTerms = ReadonlyMap<string, string>;
/** What the doors of a page read: the terminals, and by session where one runs that has none. */
type DoorFacts = { open: OpenTerms; busy: ReadonlyMap<string, BusyPlace> };
const DoorContext = createContext<DoorFacts>({ open: new Map(), busy: new Map() });

/** `live`: a row of the terminals forgets a session that was silent for hours, and the daemon still says which one it is in. */
export function openTerms(rows: readonly TermRow[], live: readonly LiveStatusRow[] = []): OpenTerms {
  const out = new Map<string, string>();
  const over = new Set<string>();
  for (const t of rows) {
    if (t.stale || t.pane_dead) over.add(t.id);
    else if (t.session_id) out.set(t.session_id, t.id);
  }
  for (const r of live) {
    if (r.place === "terminal" && r.term && !out.has(r.session_id) && !over.has(r.term)) out.set(r.session_id, r.term);
  }
  return out;
}

/** One read of the terminals, and of the sessions that run now, for every door below it. A door outside of it knows of none. */
export function OpenTermsProvider({ children }: { children: ReactNode }): ReactElement {
  const admitted = useIdentity()?.terminal_admitted === true;
  const { data } = useQuery({ ...termsQueryOptions, enabled: admitted });
  const { rows: live } = useLiveSessions({ enabled: admitted });
  const facts = useMemo(() => ({ open: openTerms(data ?? [], live), busy: busyPlaces(live, data ?? []) }), [data, live]);
  return <DoorContext.Provider value={facts}>{children}</DoorContext.Provider>;
}

export type DoorSession = Pick<SessionRow, "session_id" | "segment_of">;

/**
 * Where a session goes on. `open`: it runs in a terminal of kb now, and `term` is that one. `busy`: the daemon says
 * that it runs outside kb, or inside a terminal that is not its own; `to` then starts a second copy, and is null when
 * its id cannot be resumed. `go`: the launcher. A live session of which the daemon does not say where it runs is a
 * `go` too: that it has no terminal does not say it.
 */
export type ContinueDoor =
  | { kind: "busy"; where: BusyPlace; to: string | null; label: string; title: string }
  | { kind: "open"; term: string; to: string; label: "Open terminal"; title: string }
  | { kind: "go"; to: string; label: "Go on"; title: string };

/**
 * The one way to go on with a session, or null when there is none. `known`: the terminal the daemon has already
 * named for this session to this caller (the session page's own read), so the page need not wait for the list.
 */
export function useContinueDoor(session: DoorSession, known?: string): ContinueDoor | null {
  const identity = useIdentity();
  const { open, busy } = useContext(DoorContext);
  // A part of a long session runs where the session does.
  const whole = session.segment_of ?? session.session_id;
  const term = open.get(whole) ?? known;
  if (identity?.terminal_admitted !== true && known === undefined) return null;
  if (term !== undefined) {
    return { kind: "open", term, to: buildHubUrl({ id: term }), label: "Open terminal", title: "It runs in a terminal now" };
  }
  const where = busy.get(whole);
  const launcher =
    resumeRefusal(session) === null
      ? buildHubUrl({ launch: true, resume: session.session_id, anyway: where !== undefined })
      : null;
  if (where !== undefined) {
    return {
      kind: "busy",
      where,
      to: launcher,
      label: busyLabel(where),
      title: where === "outside" ? "It runs now, but in no terminal of kb" : "It runs now in one of your terminals",
    };
  }
  if (launcher === null) return null;
  return {
    kind: "go",
    to: launcher,
    label: "Go on",
    title: "Opens the launcher with this session. Nothing starts until you confirm.",
  };
}

export function ContinueInTerminal({
  session,
  known,
  className,
  tabIndex,
  onClick,
}: {
  session: DoorSession;
  known?: string;
  className?: string;
  /// -1 inside a list row that is not the list's Tab stop.
  tabIndex?: number;
  onClick?: (e: MouseEvent<HTMLAnchorElement>) => void;
}): ReactElement | null {
  const door = useContinueDoor(session, known);
  if (door === null) return null;
  if (door.kind === "busy") {
    return (
      <span className="kb-ses__row-busy" data-testid="running-elsewhere" title={door.title}>
        {door.label}
      </span>
    );
  }
  return (
    <Link
      to={door.to}
      className={className}
      tabIndex={tabIndex}
      data-testid="continue-in-terminal"
      title={door.title}
      onClick={(e) => {
        onClick?.(e);
        if (door.kind === "open") focusOnOpen(e, door.term);
      }}
    >
      {door.label}
    </Link>
  );
}
