// WAYS-BUTTON - the one quiet line of a terminal that begins at an earlier message, until the first message is sent in
// it. It offers to put the chosen message on the prompt: only on a press, whole, and never sent. After going back it
// also leads to the earlier way. It wears the box of the messages that wait (`prompts/whenDone.css`), as
// `SwitchedWay` does, so the grid keeps its size when it comes and goes.

import { useContext, useEffect, useId, useRef, useState, type ReactElement } from "react";
import { Link } from "react-router-dom";
import type { TermRow } from "../../api/terms";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { focusOnOpen } from "../focusIntent";
import { buildHubUrl } from "../hub/termHub";
import { WaysLineContext, type WaysLineFacts } from "./lineContext";
import { pressId } from "./useWaysActs";
import { NoWay } from "./waysApi";
import { PUT, RETURN } from "./waysModel";
import "../prompts/whenDone.css";
import "../../components/sessions/ways.css";

export interface WayStartLineProps {
  term: TermRow | undefined;
  /** As for the messages that wait: a row above a composer, or over the corner of the pane. */
  place: "foot" | "over";
}

export function WayStartLine({ term, place }: WayStartLineProps): ReactElement | null {
  const facts = useContext(WaysLineContext);
  if (facts === null || term === undefined || term.pane_dead || term.ended !== undefined) return null;
  return <Line key={facts.request} facts={facts} place={place} />;
}

function Line({ facts, place }: { facts: WaysLineFacts; place: "foot" | "over" }): ReactElement {
  const { line, acts, step, mine, termId } = facts;
  const noteId = useId();
  const [no, setNo] = useState<{ words: string; term: string | null } | null>(null);
  const [busy, setBusy] = useState(false);
  const inFlight = useRef(false);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const [returning] = useState(pressId);
  const from = step?.from_session_id ?? mine?.from;
  const turnId = step?.turn_id ?? mine?.turnId;

  const goTo = async (sid: string): Promise<void> => {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    setNo(null);
    try {
      await acts.returnTo(sid, returning);
    } catch (e) {
      if (mounted.current) setNo({ words: e instanceof NoWay ? e.message : "That did not work. Press again.", term: e instanceof NoWay ? e.term : null });
    } finally {
      inFlight.current = false;
      if (mounted.current) setBusy(false);
    }
  };

  return (
    <section className={`kb-whendone kb-whendone--${place} kb-ways__switched`} aria-label="Ways" data-testid="way-start">
      <SentWatch facts={facts} />
      <div className="kb-whendone__box">
        <div className="kb-whendone__mark">
          <p className="kb-whendone__note kb-whendone__note--stop" id={noteId} role="status" data-testid="way-start-says">
            {no?.words ?? line.says}
          </p>
          {no !== null && no.term !== null ? (
            <Link
              className="kb-whendone__btn"
              to={buildHubUrl({ id: no.term })}
              data-testid="way-start-open"
              onClick={(e) => focusOnOpen(e, no.term ?? "")}
            >
              Open
            </Link>
          ) : null}
          {line.put && from !== undefined && turnId !== undefined ? (
            <button type="button" className="kb-whendone__btn" data-testid="way-start-put" aria-describedby={noteId} onClick={() => void acts.put(from, turnId, mine)}>
              {PUT}
            </button>
          ) : null}
          {line.back && step !== null ? (
            <button
              type="button"
              className="kb-whendone__btn"
              data-testid="way-start-return"
              data-term={termId}
              aria-describedby={noteId}
              aria-disabled={busy ? true : undefined}
              onClick={() => void goTo(step.from_session_id)}
            >
              {RETURN}
            </button>
          ) : null}
        </div>
      </div>
    </section>
  );
}

/** The first message was sent as soon as the new conversation works; the line is over then. */
function SentWatch({ facts }: { facts: WaysLineFacts }): null {
  const { rows } = useLiveSessions();
  const { termId, step, mine, onSent } = facts;
  const works = rows.some((r) => r.term === termId && r.state === "working" && (step === null ? r.session_id !== mine?.from : r.session_id === step.session_id));
  useEffect(() => {
    if (works) onSent();
  }, [works, onSent]);
  return null;
}
