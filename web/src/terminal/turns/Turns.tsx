// The queue of heavy jobs on the Terminals page: one line while there is one, its list with "Go first"
// and "Stop", and a mark on the row of a terminal that has a job in it. Nothing is drawn without a
// queue. `TurnsProvider` stands around the page and asks once for all of it.
//
// No event says that the queue changed, so it is read like the memory figures beside it: finite
// staleTime, a slow poll only while the page is mounted and in sight. While a job is being ended the
// poll is quick, until it is gone.

import { createContext, useContext, useId, useMemo, useRef, useState, type ReactElement, type ReactNode } from "react";
import { Link } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import type { TermTurn } from "../../api/generated/TermTurn";
import type { TermTurnAct } from "../../api/generated/TermTurnAct";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { toast } from "../../lib/toast";
import { buildHubUrl, FROM_HUB_STATE, type HubRow } from "../hub/termHub";
import { MEMORY_POLL_MS, MEMORY_STALE_MS } from "../pause/usePause";
import { actOnTurn, fetchTurns, TERM_TURNS_KEY } from "./turnsApi";
import {
  canGoFirst,
  failureText,
  jobName,
  queueLine,
  stateWords,
  stopQuestion,
  turnsByTerminal,
  turnWord,
  type TurnWord,
} from "./turnsModel";
import "./turns.css";

const ENDING_POLL_MS = 2_000;

interface Queue {
  turns: readonly TermTurn[];
  byTerminal: ReadonlyMap<string, TermTurn["state"]>;
}
const EMPTY: Queue = { turns: [], byTerminal: new Map() };
const TurnsContext = createContext<Queue>(EMPTY);

export function TurnsProvider({ children }: { children: ReactNode }): ReactElement {
  const q = useQuery({
    queryKey: TERM_TURNS_KEY,
    queryFn: ({ signal }) => fetchTurns(signal),
    staleTime: MEMORY_STALE_MS,
    refetchOnWindowFocus: true,
    retry: false,
    refetchInterval: ({ state }) => {
      // A host without the queue has none the next time either.
      if (state.data === null) return false;
      return state.data?.turns.some((t) => t.stopping) === true ? ENDING_POLL_MS : MEMORY_POLL_MS;
    },
  });
  // An old answer would go on counting minutes for jobs that may be over.
  const turns = q.isError ? undefined : q.data?.turns;
  const value = useMemo<Queue>(
    () => (turns === undefined || turns.length === 0 ? EMPTY : { turns, byTerminal: turnsByTerminal(turns) }),
    [turns],
  );
  return <TurnsContext.Provider value={value}>{children}</TurnsContext.Provider>;
}

const MARK = { running: Icon.Play, waiting: Icon.Clock, ending: Icon.Stop } as const;

function StateIcon({ word }: { word: TurnWord }): ReactElement {
  const Mark = MARK[word];
  return <Mark className="kb-turns__icon" aria-hidden="true" width={14} height={14} />;
}

/** The mark on a terminal's row; nothing for one that has no job in the queue. */
export function TurnMark({ termId }: { termId: string }): ReactElement | null {
  const state = useContext(TurnsContext).byTerminal.get(termId);
  if (state === undefined) return null;
  return (
    <span className="kb-hub__state kb-turns__mark" data-testid="hub-turn" data-state={state}>
      <StateIcon word={state} />
      {state === "running" ? "heavy job" : "waits for its turn"}
    </span>
  );
}

function Terminal({ id, rows }: { id: string | null; rows: readonly HubRow[] }): ReactElement {
  const row = rows.find((r) => r.term.id === id);
  if (id === null) return <span className="kb-turns__more">not started in a terminal of kb</span>;
  if (row === undefined) return <span className="kb-turns__more">terminal {id}</span>;
  return (
    <Link className="kb-turns__term" to={buildHubUrl({ id })} state={FROM_HUB_STATE} dir="auto" data-testid="turn-terminal">
      {row.title}
    </Link>
  );
}

/** `now` is the page's own clock, in milliseconds; `rows` are its terminals. */
export function TurnsStrip({ rows, now }: { rows: readonly HubRow[]; now: number }): ReactElement | null {
  const { turns } = useContext(TurnsContext);
  const confirm = useConfirmOptional();
  const qc = useQueryClient();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const list = useRef<HTMLUListElement | null>(null);
  const listId = useId();
  if (turns.length === 0) return null;

  const act = async (t: TermTurn, what: TermTurnAct): Promise<void> => {
    if (what === "stop" && (confirm === null || !(await confirm({ ...stopQuestion(t), danger: true })))) return;
    setBusy(true);
    try {
      // A read that is under way would put the queue back as it was.
      await qc.cancelQueries({ queryKey: TERM_TURNS_KEY });
      qc.setQueryData(TERM_TURNS_KEY, await actOnTurn(t.id, what));
    } catch (e) {
      toast.err(failureText(e));
      void qc.invalidateQueries({ queryKey: TERM_TURNS_KEY });
    } finally {
      setBusy(false);
      // The button that was pressed may be gone with what it did.
      if (document.activeElement === document.body) list.current?.focus();
    }
  };

  return (
    <section className="kb-turns" data-testid="turns" aria-label="Heavy jobs">
      <div className="kb-turns__row">
        <p className="kb-turns__line" data-testid="turns-line">
          <span className="kb-turns__head">Heavy jobs:</span> {queueLine(turns, now)}
        </p>
        <button
          type="button"
          className="kb-turns__btn kb-turns__toggle"
          data-testid="turns-toggle"
          aria-expanded={open}
          aria-controls={open ? listId : undefined}
          onClick={() => setOpen((v) => !v)}
        >
          <Icon.Chevron aria-hidden="true" width={14} height={14} className={open ? "kb-turns__chev is-open" : "kb-turns__chev"} />
          <span>{open ? "Less" : "All jobs"}</span>
        </button>
      </div>
      {open ? (
        <ul className="kb-turns__list" id={listId} ref={list} tabIndex={-1} aria-label="Heavy jobs in their order" data-testid="turns-list">
          {turns.map((t) => (
            <li className="kb-turns__job" key={t.id} data-testid="turn" data-state={turnWord(t)}>
              <span className="kb-turns__what">
                <StateIcon word={turnWord(t)} />
                <span className="kb-turns__name" dir="auto">
                  {jobName(t)}
                </span>
                <span>{stateWords(t, now)}</span>
                <Terminal id={t.term_id} rows={rows} />
              </span>
              <span className="kb-turns__acts">
                {canGoFirst(t, turns) ? (
                  <button
                    type="button"
                    className="kb-turns__btn"
                    data-testid="turn-first"
                    aria-label={`Go first: ${jobName(t)}`}
                    disabled={busy}
                    onClick={() => void act(t, "first")}
                  >
                    Go first
                  </button>
                ) : null}
                {t.stopping ? null : (
                  <button
                    type="button"
                    className="kb-turns__btn"
                    data-testid="turn-stop"
                    aria-label={`Stop: ${jobName(t)}`}
                    disabled={busy}
                    onClick={() => void act(t, "stop")}
                  >
                    Stop
                  </button>
                )}
              </span>
            </li>
          ))}
        </ul>
      ) : null}
    </section>
  );
}
