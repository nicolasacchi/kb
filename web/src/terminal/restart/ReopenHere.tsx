// The buttons on the card of one terminal that a restart of the machine closed, while the round is open: a browser
// that brings its windows back lands there, not on the list. "Reopen" joins the one line of everything that is being
// opened, and "Reopen all" is beside it.

import type { ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { actOf, standOf } from "./restartModel";
import { useRestart, useRestartPress } from "./useRestart";
import type { TermRestart } from "../../api/generated/TermRestart";
import type { TermRestartRow } from "../../api/generated/TermRestartRow";

export interface ReopenHereProps {
  round: NonNullable<TermRestart["round"]>;
  at: TermRestartRow;
}

/** Null: no round names it, or it is open again. */
export function useReopenHere(termId: string): ReopenHereProps | null {
  const round = useRestart()?.round;
  const at = round?.rows.find((r) => r.id === termId);
  return round === undefined || at === undefined || at.step === "open" ? null : { round, at };
}

export function ReopenHere({ round, at }: ReopenHereProps): ReactElement {
  const { press, failure } = useRestartPress();
  const act = actOf(at, null);
  // Whatever kept it closed, here he can try again: the card says what else there is.
  const waits = act.kind === "wait";
  const closed = round.rows.filter((r) => r.step === "closed").map((r) => r.id);
  const { run } = round;
  const why = failure ?? (at.step === "failed" ? standOf(at, 0).word : null);
  return (
    <>
      {why === null ? null : (
        <p className="kb-pausecard__failure" role="alert" data-testid="reopen-here-failure">
          {why}
        </p>
      )}
      <button
        type="button"
        className="kb-pausecard__primary"
        data-testid="pause-card-resume"
        aria-disabled={waits || undefined}
        onClick={() => {
          if (!waits) void press("reopen", [at.id]);
        }}
      >
        <Icon.Play aria-hidden="true" width={14} height={14} />
        <span>{waits ? act.label : "Reopen"}</span>
      </button>
      {run !== undefined || closed.some((id) => id !== at.id) ? (
        <button
          type="button"
          className="kb-pausecard__btn"
          data-testid="reopen-here-all"
          aria-disabled={run !== undefined || undefined}
          onClick={() => {
            if (run === undefined) void press("reopen", closed);
          }}
        >
          {run === undefined ? `Reopen all (${closed.length})` : `Reopening ${run.n} of ${run.of}`}
        </button>
      ) : null}
    </>
  );
}
