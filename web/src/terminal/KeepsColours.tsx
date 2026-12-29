// LOOKLIVE - the one line of a terminal whose program cannot follow the theme: it keeps the kind it was started in,
// and the terminal with it, so everything stays readable. Two ways out: start it again in the other kind (the pause
// and the resume of the same session, under the same address) or draw it on the other ground as it is. The third
// button says that it is fine like this.
//
// A program that does follow can be of the other kind too: the theme changed on a page without the terminal, or another
// device changed it. Opening a terminal never changes it, so the same box says it and offers the change.
//
// It wears the box of the messages that wait (`prompts/whenDone.css`): over a corner of the pane, or a row above a
// composer, so the grid keeps its size when it comes and goes.

import { useId, useState, useSyncExternalStore, type ReactElement } from "react";
import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import { Icon } from "@kb/ui/icons";
import type { TermRow } from "../api/terms";
import { useLiveSessions } from "../hooks/useLiveSessions";
import { isLaunchHarness } from "../lib/termLaunch";
import { toast } from "../lib/toast";
import { canPauseNow, canResume } from "./pause/pauseModel";
import { resumeFailureText, runResume, usePauseActions } from "./pause/usePause";
import { chooseKind } from "./liveLook";
import { keptKind, otherKind, setTerminalKind, type TerminalKind } from "./termStyles";
import { termsQueryOptions } from "./useTerms";
import "./prompts/whenDone.css";
import "./termLook.css";

/** Between two reads of the list while a program that is started again stops, and how long that may take. */
export const STOP_POLL_MS = 1_000;
export const STOP_WAIT_MS = 60_000;

type Stopped = "ended" | "lost" | "runs" | "asked-off" | "slow";

/**
 * How the pause of `id` went. The list is read again and again, for a bounded time: the page that asked is gone with
 * the terminal's screen, so nothing else is sure to read it.
 */
async function stopped(qc: QueryClient, id: string): Promise<Stopped> {
  const until = Date.now() + STOP_WAIT_MS;
  let stopping = false;
  let calm = 0;
  while (Date.now() < until) {
    const rows = await qc.fetchQuery({ ...termsQueryOptions, staleTime: 0 }).catch(() => null);
    const row = rows?.find((r) => r.id === id);
    if (row?.ended !== undefined) return canResume(row) ? "ended" : "lost";
    if (row?.pausing !== undefined) {
      stopping = true;
      calm = 0;
    } else if (rows !== null && (calm += 1) === 2) {
      // Twice, because one read can fall between two steps of the stop.
      return stopping ? "runs" : "asked-off";
    }
    await new Promise<void>((done) => setTimeout(done, STOP_POLL_MS));
  }
  return "slow";
}

const SAID: Partial<Record<Stopped, string>> = {
  lost: "It has stopped, but kb cannot resume it by itself. Its page says what can be done.",
  runs: "It did not stop, so it keeps its colours.",
  slow: "It is still stopping. Resume it from its page when it has.",
};

function subscribe(fn: () => void): () => void {
  window.addEventListener(THEME_APPLIED_EVENT, fn);
  return () => window.removeEventListener(THEME_APPLIED_EVENT, fn);
}

export interface KeepsColoursProps {
  /** Its row in the list; without one there is nothing to say. */
  term: TermRow | undefined;
  /** As for the messages that wait: a row above a composer, or over the corner of the pane. */
  place: "foot" | "over";
}

export function KeepsColours({ term, place }: KeepsColoursProps): ReactElement | null {
  const id = term?.id ?? "";
  const kept = useSyncExternalStore(subscribe, () => keptKind(id));
  const off = useSyncExternalStore(subscribe, () => otherKind(id));
  if (term === undefined || term.pane_dead) return null;
  if (kept !== null) return <Line term={term} kept={kept} place={place} />;
  return off === null ? null : <OffLine termId={id} kind={off} place={place} />;
}

function OffLine({ termId, kind, place }: { termId: string; kind: TerminalKind; place: "foot" | "over" }): ReactElement {
  const noteId = useId();
  const other: TerminalKind = kind === "dark" ? "light" : "dark";
  return (
    <section className={`kb-whendone kb-whendone--${place} kb-keepscolours`} aria-label="Colours" data-testid="other-colours">
      <div className="kb-whendone__box">
        <Icon.Contrast className="kb-whendone__icon" aria-hidden="true" width={14} height={14} />
        <div className="kb-whendone__mark">
          <p className="kb-whendone__note kb-whendone__note--stop" id={noteId} role="status">
            This terminal is {kind}.
          </p>
          <button
            type="button"
            className="kb-whendone__btn"
            data-testid="other-colours-change"
            aria-describedby={noteId}
            title="On every device that shows it"
            onClick={() => chooseKind(termId, other)}
          >
            Change to {other}
          </button>
          <button
            type="button"
            className="kb-whendone__btn"
            data-testid="other-colours-keep"
            aria-describedby={noteId}
            title="Do not say this again for this terminal"
            onClick={() => setTerminalKind(termId, kind)}
          >
            Keep {kind}
          </button>
        </div>
      </div>
    </section>
  );
}

function Line({ term, kept, place }: { term: TermRow; kept: TerminalKind; place: "foot" | "over" }): ReactElement {
  const qc = useQueryClient();
  const { pause } = usePauseActions();
  const { rows } = useLiveSessions();
  const [busy, setBusy] = useState(false);
  const noteId = useId();
  const other: TerminalKind = kept === "dark" ? "light" : "dark";
  // Without a session it would stop and not come back.
  const restarts = canPauseNow(term) && isLaunchHarness(term.harness) && !!(term.session_id ?? term.resume_sid);

  const restart = async (): Promise<void> => {
    if (busy) return;
    setBusy(true);
    try {
      // Asks first when the session works or is not saved, and says a refusal itself.
      await pause(term, rows.find((r) => r.term === term.id));
      const how = await stopped(qc, term.id);
      if (how === "ended") {
        const r = await runResume(qc, term.id, other);
        if (r !== null && !r.ok) toast.err(resumeFailureText(r.error));
      } else if (SAID[how] !== undefined) toast.err(SAID[how]);
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className={`kb-whendone kb-whendone--${place} kb-keepscolours`} aria-label="Colours" data-testid="keeps-colours">
      <div className="kb-whendone__box">
        <Icon.Contrast className="kb-whendone__icon" aria-hidden="true" width={14} height={14} />
        <div className="kb-whendone__mark">
          <p className="kb-whendone__note kb-whendone__note--stop" id={noteId} role="status">
            This program keeps its {kept} colours until it restarts.
          </p>
          {restarts ? (
            <button
              type="button"
              className="kb-whendone__btn"
              data-testid="keeps-colours-restart"
              // Not `disabled`: the button that was pressed keeps the keyboard.
              aria-disabled={busy || term.pausing !== undefined}
              aria-describedby={noteId}
              title="Stops it and goes on with the same session"
              onClick={() => void restart()}
            >
              Restart in {other}
            </button>
          ) : null}
          <button
            type="button"
            className="kb-whendone__btn"
            data-testid="keeps-colours-anyway"
            aria-describedby={noteId}
            title={`Only the ground changes. The program goes on with its ${kept} colours.`}
            onClick={() => setTerminalKind(term.id, other)}
          >
            Show on {other} anyway
          </button>
          <button
            type="button"
            className="kb-whendone__btn"
            data-testid="keeps-colours-keep"
            aria-describedby={noteId}
            title="Do not say this again for this terminal"
            onClick={() => setTerminalKind(term.id, kept)}
          >
            Keep {kept}
          </button>
        </div>
      </div>
    </section>
  );
}
