// WAYS-SEEN - the one quiet line of a terminal whose tool went to another way of the conversation by its own command:
// the terminal is the same, what is in it is not. It says where the first one is, and it can be closed; then it is
// not said again for this session in this browser. A way that kb itself made says so in the list instead.
//
// It wears the box of the messages that wait (`prompts/whenDone.css`), so the grid keeps its size when it comes.

import { useId, useState, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import type { TermRow } from "../api/terms";
import { useWayDoor, WayLink } from "../components/sessions/WaysLine";
import type { SessionWay } from "../api/generated/SessionWay";
import { switchedWords } from "../lib/sessionWays";
import "./prompts/whenDone.css";

const CLOSED_KEY = "kb:term.ways-closed";
const MAX_CLOSED = 50;

function closed(): string[] {
  try {
    const held: unknown = JSON.parse(localStorage.getItem(CLOSED_KEY) ?? "[]");
    return Array.isArray(held) ? held.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

function close(id: string): void {
  try {
    localStorage.setItem(CLOSED_KEY, JSON.stringify([...closed().filter((x) => x !== id), id].slice(-MAX_CLOSED)));
  } catch {
    // Without a store it comes back with the page.
  }
}

const SWITCHES: ReadonlySet<SessionWay["kind"]> = new Set<SessionWay["kind"]>(["way", "back", "continued", "same"]);

/** What the tool did in this terminal, while it ran; null when it did not, or when that is not known. */
export function switchedTo(term: TermRow | undefined): SessionWay | null {
  const origin = term?.origin;
  if (term === undefined || origin === undefined || term.pane_dead || term.ended !== undefined) return null;
  if (origin.by !== "tool" || !SWITCHES.has(origin.kind)) return null;
  // The terminal was opened with the other one, so it was here that it changed. A copy of Claude Code has the times of
  // what it copied, which can be older than the terminal.
  if (term.resume_sid !== null && term.resume_sid === origin.session_id) return origin;
  return origin.at_unix !== undefined && term.started_unix !== null && origin.at_unix >= term.started_unix ? origin : null;
}

export interface SwitchedWayProps {
  term: TermRow | undefined;
  /** As for the messages that wait: a row above a composer, or over the corner of the pane. */
  place: "foot" | "over";
}

export function SwitchedWay({ term, place }: SwitchedWayProps): ReactElement | null {
  const way = switchedTo(term);
  const id = term?.session_id ?? term?.id ?? "";
  return way === null ? null : <Line key={id} id={id} way={way} place={place} />;
}

function Line({ id, way, place }: { id: string; way: SessionWay; place: "foot" | "over" }): ReactElement | null {
  const [gone, setGone] = useState(() => closed().includes(id));
  const door = useWayDoor(way);
  const noteId = useId();
  if (gone || door === null) return null;
  return (
    <section className={`kb-whendone kb-whendone--${place} kb-ways__switched`} aria-label="Ways" data-testid="switched-way">
      <div className="kb-whendone__box">
        <div className="kb-whendone__mark">
          <p className="kb-whendone__note kb-whendone__note--stop" id={noteId} role="status">
            {switchedWords(way)}
          </p>
          <WayLink door={door} className="kb-whendone__btn" testId="switched-way-open">
            Open
          </WayLink>
          <button
            type="button"
            className="kb-whendone__btn"
            data-testid="switched-way-close"
            aria-label="Close this line"
            aria-describedby={noteId}
            onClick={() => {
              close(id);
              setGone(true);
            }}
          >
            <Icon.X aria-hidden="true" width={14} height={14} />
          </button>
        </div>
      </div>
    </section>
  );
}
