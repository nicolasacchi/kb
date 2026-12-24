// DISP14 — one row per act, threads indented by parent/root: who (label,
// harness, session) did what (verb) to whom (target), its state and age.

import { useMemo, type ReactElement } from "react";
import type { DispatchAct } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import { relativeAge } from "../../lib/time";
import {
  chainSummaries,
  isDeliverable,
  ruleDecisionText,
  stateTone,
  targetText,
  type ChainSummary,
  type ThreadRow,
} from "../../lib/dispatchBoard";
import { SenderChip } from "./SenderChip";
import { PausedTarget } from "./PausedTarget";

export interface ActListProps {
  rows: ThreadRow[];
  /** Every act, for the stop-chain test (a root row offers it when the thread is stoppable). */
  acts: DispatchAct[];
  canAct: boolean;
  actions: DispatchActions;
  onStopChain: (root: string) => void;
  now?: number;
}

/** DISP24: one summary row per chain, ahead of its first act: who started it, how big, how much is still open. */
function ChainRow({
  sum,
  canAct,
  actions,
  onStopChain,
}: {
  sum: ChainSummary;
  canAct: boolean;
  actions: DispatchActions;
  onStopChain: (root: string) => void;
}): ReactElement {
  const key = `stop:${sum.root}`;
  const err = actions.error(key);
  return (
    <li className="kb-dispatch__chain" data-testid="dispatch-chain" data-root={sum.root}>
      <span className="kb-dispatch__chain-title">
        Chain <span className="kb-dispatch__id">{sum.root}</span> by {sum.actor}
      </span>
      <span className="kb-dispatch__chain-stats" data-testid="dispatch-chain-stats">
        {sum.children} {sum.children === 1 ? "child" : "children"} · {sum.open} open · depth {sum.depth}
      </span>
      {sum.undelivered > 0 && (
        <button
          type="button"
          className="kb-dispatch__btn kb-dispatch__btn--quiet"
          disabled={!canAct || actions.busy(key)}
          onClick={() => onStopChain(sum.root)}
          aria-label={`Stop chain ${sum.root}`}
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
}

export function ActList({ rows, acts, canAct, actions, onStopChain, now }: ActListProps) {
  const summaries = useMemo(() => new Map(chainSummaries(acts).map((s) => [s.root, s] as const)), [acts]);
  const seenRoots = new Set<string>();
  return (
    <ol className="kb-dispatch__acts" data-testid="dispatch-acts">
      {rows.flatMap(({ act, indent }) => {
        const out: ReactElement[] = [];
        const sum = summaries.get(act.root);
        if (sum && !seenRoots.has(act.root)) {
          seenRoots.add(act.root);
          out.push(<ChainRow key={`chain:${act.root}`} sum={sum} canAct={canAct} actions={actions} onStopChain={onStopChain} />);
        }
        out.push(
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
                {act.hold_reason ? ` (${act.hold_reason})` : ""}
              </span>
            )}
            <PausedTarget act={act} canAct={canAct} />
            {ruleDecisionText(act) && (
              <span className="kb-dispatch__rule-by" data-testid="dispatch-rule-by">
                {ruleDecisionText(act)}
              </span>
            )}
            <span className="kb-dispatch__age">{relativeAge(act.at, now)}</span>
          </li>,
        );
        return out;
      })}
    </ol>
  );
}

export default ActList;
