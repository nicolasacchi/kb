// DISP14 — the always-visible kill switches: the global Pause toggle and a
// Hands-off toggle per session. Both are operator-only routes; with the
// terminal tier not admitted they render disabled with the reason.

import type { DispatchPolicy } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import type { SessionToggle } from "../../lib/dispatchBoard";

export interface PolicyBarProps {
  policy: DispatchPolicy | null;
  toggles: SessionToggle[];
  canAct: boolean;
  actions: DispatchActions;
  onPause: (paused: boolean) => void;
  onHandsOff: (sessionId: string, on: boolean) => void;
}

export function PolicyBar({ policy, toggles, canAct, actions, onPause, onHandsOff }: PolicyBarProps) {
  const paused = policy?.paused === true;
  const pauseErr = actions.error("pause");
  return (
    <section className="kb-dispatch__policy" aria-label="Dispatch controls" data-testid="dispatch-policy">
      <div className="kb-dispatch__pause">
        <button
          type="button"
          className={`kb-dispatch__btn kb-dispatch__btn--pause${paused ? " is-on" : ""}`}
          aria-pressed={paused}
          disabled={!canAct || policy === null || actions.busy("pause")}
          onClick={() => onPause(!paused)}
          data-testid="dispatch-pause"
        >
          {paused ? "Paused: resume dispatch" : "Pause all dispatch"}
        </button>
        <span className="kb-dispatch__hint">
          {paused
            ? "Nothing is delivered anywhere until you resume."
            : "Stops every delivery at once. Acts already delivered are not recalled."}
        </span>
      </div>
      {pauseErr && (
        <p className="kb-dispatch__err" role="alert">
          {pauseErr}
        </p>
      )}
      {toggles.length > 0 && (
        <ul className="kb-dispatch__handsoff" aria-label="Hands-off per session">
          {toggles.map((s) => {
            const key = `hands:${s.id}`;
            const err = actions.error(key);
            return (
              <li key={s.id} className="kb-dispatch__handsoff-row" data-testid="dispatch-handsoff-row" data-session-id={s.id}>
                <span className="kb-dispatch__who">
                  {s.harness ? `${s.harness} ` : ""}
                  {s.id}
                </span>
                <button
                  type="button"
                  className={`kb-dispatch__btn kb-dispatch__btn--quiet${s.handsOff ? " is-on" : ""}`}
                  aria-pressed={s.handsOff}
                  aria-label={`Hands-off ${s.id}`}
                  disabled={!canAct || policy === null || actions.busy(key)}
                  onClick={() => onHandsOff(s.id, !s.handsOff)}
                >
                  {s.handsOff ? "Hands-off: on" : "Hands-off"}
                </button>
                {err && (
                  <span className="kb-dispatch__err" role="alert">
                    {err}
                  </span>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

export default PolicyBar;
