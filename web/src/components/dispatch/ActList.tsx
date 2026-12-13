// DISP14 — one row per act, threads indented by parent/root: who (label,
// harness, session) did what (verb) to whom (target), its state and age.

import type { DispatchAct } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import { relativeAge } from "../../lib/time";
import { chainStoppable, isDeliverable, stateTone, targetText, type ThreadRow } from "../../lib/dispatchBoard";
import { SenderChip } from "./SenderChip";

export interface ActListProps {
  rows: ThreadRow[];
  /** Every act, for the stop-chain test (a root row offers it when the thread is stoppable). */
  acts: DispatchAct[];
  canAct: boolean;
  actions: DispatchActions;
  onStopChain: (root: string) => void;
  now?: number;
}

export function ActList({ rows, acts, canAct, actions, onStopChain, now }: ActListProps) {
  return (
    <ol className="kb-dispatch__acts" data-testid="dispatch-acts">
      {rows.map(({ act, indent }) => {
        const isRoot = act.parent === null || act.id === act.root;
        const stoppable = isRoot && chainStoppable(acts, act.root);
        const key = `stop:${act.root}`;
        const err = stoppable ? actions.error(key) : null;
        return (
          <li
            key={act.id}
            className={`kb-dispatch__act kb-dispatch__act--indent-${indent}`}
            data-testid="dispatch-act"
            data-act-id={act.id}
            data-indent={indent}
          >
            <span className="kb-dispatch__id">{act.id}</span>
            <SenderChip act={act} />
            <span className="kb-dispatch__verb">{act.kind}</span>
            <span className="kb-dispatch__arrow" aria-hidden="true">
              to
            </span>
            <span className="kb-dispatch__target">{targetText(act)}</span>
            {isDeliverable(act) && (
              <span
                className={`kb-dispatch__state kb-dispatch__state--${stateTone(act.state)}`}
                data-testid="dispatch-state"
                data-state={act.state}
              >
                {act.state}
                {act.unconfirmed ? " (unconfirmed)" : ""}
              </span>
            )}
            <span className="kb-dispatch__age">{relativeAge(act.at, now)}</span>
            {stoppable && (
              <button
                type="button"
                className="kb-dispatch__btn kb-dispatch__btn--quiet"
                disabled={!canAct || actions.busy(key)}
                onClick={() => onStopChain(act.root)}
                aria-label={`Stop chain ${act.root}`}
              >
                Stop chain
              </button>
            )}
            {err && (
              <span className="kb-dispatch__err" role="alert">
                {err}
              </span>
            )}
          </li>
        );
      })}
    </ol>
  );
}

export default ActList;
