// HUBHOST — "Continue in terminal": the door from a session (its page, a list
// row) into the Terminals hub. Every session has it, whatever its tool, its
// folder and its age: it leads to the terminal the session runs in now, else to
// the launcher, `/terminals?launch=1&resume=<sid>`, which asks for whatever is
// missing. It is a LINK, never a launch: the operator confirms there. Shown only
// when the terminal tier is admitted.

import { createContext, useContext, useMemo, type MouseEvent, type ReactElement, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import type { SessionRow } from "../api/generated/SessionRow";
import type { TermRow } from "../api/terms";
import { useIdentity } from "../hooks/useArtifactHost";
import { resumeRefusal } from "../terminal/hub/launchResume";
import { buildHubUrl } from "../terminal/hub/termHub";
import { termsQueryOptions } from "../terminal/useTerms";

/** By session, the terminal it runs in now. */
type OpenTerms = ReadonlyMap<string, string>;
const OpenTermsContext = createContext<OpenTerms>(new Map());

export function openTerms(rows: readonly TermRow[]): OpenTerms {
  const out = new Map<string, string>();
  for (const t of rows) {
    if (t.session_id && !t.stale && !t.pane_dead) out.set(t.session_id, t.id);
  }
  return out;
}

/** One read of the terminals for every door below it. A door outside of it knows of none. */
export function OpenTermsProvider({ children }: { children: ReactNode }): ReactElement {
  const admitted = useIdentity()?.terminal_admitted === true;
  const { data } = useQuery({ ...termsQueryOptions, enabled: admitted });
  const open = useMemo(() => openTerms(data ?? []), [data]);
  return <OpenTermsContext.Provider value={open}>{children}</OpenTermsContext.Provider>;
}

export type DoorSession = Pick<SessionRow, "session_id" | "segment_of">;

export interface ContinueDoor {
  to: string;
  label: string;
  title: string;
}

/** Where a session goes on, or null when no door should render. */
export function useContinueDoor(session: DoorSession): ContinueDoor | null {
  const identity = useIdentity();
  // A part of a long session runs where the session does.
  const open = useContext(OpenTermsContext).get(session.segment_of ?? session.session_id);
  if (identity?.terminal_admitted !== true) return null;
  if (open !== undefined) {
    return { to: buildHubUrl({ id: open }), label: "Open its terminal", title: "It runs in a terminal now" };
  }
  if (resumeRefusal(session) !== null) return null;
  return {
    to: buildHubUrl({ launch: true, resume: session.session_id }),
    label: "Continue in terminal",
    title: "Opens the launcher with this session; nothing starts until you confirm",
  };
}

export function ContinueInTerminal({
  session,
  className,
  tabIndex,
  onClick,
}: {
  session: DoorSession;
  className?: string;
  /// -1 inside a list row that is not the list's Tab stop.
  tabIndex?: number;
  onClick?: (e: MouseEvent<HTMLAnchorElement>) => void;
}): ReactElement | null {
  const door = useContinueDoor(session);
  if (door === null) return null;
  return (
    <Link
      to={door.to}
      className={className}
      tabIndex={tabIndex}
      data-testid="continue-in-terminal"
      title={door.title}
      onClick={onClick}
    >
      {door.label}
    </Link>
  );
}
