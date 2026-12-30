// WAYS-SEEN - the one line about the session another one came from, and the way to a session a link names. Every
// place that shows a link draws it with these; the words are `lib/sessionWays.ts`, so no two places differ.
//
// It arrives with its row's own data, never later, so no row moves. A side that is gone is said in words and is no
// link. Beside the row's own link, never in it.

import type { ReactElement, ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import type { SessionWay } from "../../api/generated/SessionWay";
import { useIdentity } from "../../hooks/useArtifactHost";
import { originWords, wayEnd } from "../../lib/sessionWays";
import { sessionTurnUrl } from "../../lib/sessionsUrl";
import { focusOnOpen } from "../../terminal/focusIntent";
import { buildHubUrl } from "../../terminal/hub/termHub";
import { termsQueryOptions } from "../../terminal/useTerms";
import { openTerms } from "../ContinueInTerminal";
import "./ways.css";

export interface WayDoor {
  to: string;
  /** The terminal it leads to; null for the page of the session. */
  term: string | null;
}

/** Where a session goes: the terminal it runs in now, else its own page. Null when there is neither. */
export function useWayDoor(way: SessionWay): WayDoor | null {
  const admitted = useIdentity()?.terminal_admitted === true;
  const end = wayEnd(way);
  const { data } = useQuery({ ...termsQueryOptions, enabled: admitted && end !== "gone" });
  if (end === "gone") return null;
  const runs = way.session_id === undefined ? undefined : openTerms(data ?? []).get(way.session_id);
  const term = admitted ? (runs ?? (way.captured ? undefined : way.term)) : undefined;
  if (term !== undefined) return { to: buildHubUrl({ id: term }), term };
  return way.captured && way.session_id !== undefined ? { to: sessionTurnUrl(way.session_id, null), term: null } : null;
}

export function WayLink({
  door,
  className,
  testId = "way-open",
  label,
  tabIndex,
  children,
}: {
  door: WayDoor;
  className: string;
  testId?: string;
  /** What it is called where the word alone does not say it. */
  label?: string;
  tabIndex?: number;
  children: ReactNode;
}): ReactElement {
  return (
    <Link
      className={className}
      to={door.to}
      data-testid={testId}
      aria-label={label}
      tabIndex={tabIndex}
      onClick={(e) => {
        if (door.term !== null) focusOnOpen(e, door.term);
      }}
    >
      {children}
    </Link>
  );
}

/** The second line of a terminal's row. */
export function WaysLine({ origin }: { origin: SessionWay }): ReactElement {
  const door = useWayDoor(origin);
  const words = originWords(origin);
  if (door === null || origin.kind === "back") {
    return (
      <p className="kb-ways__line" data-testid="ways-line" data-kind={origin.kind}>
        <span dir="auto">{words}</span>
        {door === null ? null : (
          <WayLink door={door} className="kb-ways__open" testId="ways-open">
            Earlier way
          </WayLink>
        )}
      </p>
    );
  }
  return (
    <p className="kb-ways__line" data-testid="ways-line" data-kind={origin.kind}>
      <WayLink door={door} className="kb-ways__open" testId="ways-open">
        <span dir="auto">{words}</span>
      </WayLink>
    </p>
  );
}
