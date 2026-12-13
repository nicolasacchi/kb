// DISP14 — the Needs-you section: every act waiting on the operator, oldest
// first, with the FULL scrubbed text on screen before Approve is possible.

import type { DispatchAct } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import { relativeAge } from "../../lib/time";
import { targetText } from "../../lib/dispatchBoard";
import { SenderChip } from "./SenderChip";

export interface NeedsYouProps {
  acts: DispatchAct[];
  /** False when the caller cannot use the operator routes (terminal tier not admitted). */
  canAct: boolean;
  actions: DispatchActions;
  onApprove: (id: string) => void;
  onDeny: (id: string) => void;
  now?: number;
}

export function NeedsYou({ acts, canAct, actions, onApprove, onDeny, now }: NeedsYouProps) {
  return (
    <section className="kb-dispatch__needs" aria-labelledby="kb-dispatch-needs-h" data-testid="dispatch-needs">
      <h2 id="kb-dispatch-needs-h" className="kb-dispatch__h2">
        Needs you <span className="kb-dispatch__count">{acts.length}</span>
      </h2>
      {acts.length === 0 ? (
        <p className="kb-dispatch__quiet" data-testid="dispatch-needs-empty">
          Nothing is waiting for you.
        </p>
      ) : (
        <ul className="kb-dispatch__needs-list">
          {acts.map((a) => {
            const busy = actions.busy(`approve:${a.id}`) || actions.busy(`deny:${a.id}`);
            const err = actions.error(`approve:${a.id}`) ?? actions.error(`deny:${a.id}`);
            const text = a.body?.scrubbed ?? "";
            const ans = a.answers;
            // An answer act carries its content in `answers`, not a body.
            const reviewable = Boolean(text) || Boolean(ans);
            return (
              <li key={a.id} className="kb-dispatch__need" data-testid="dispatch-needs-row" data-act-id={a.id}>
                <div className="kb-dispatch__need-head">
                  <span className="kb-dispatch__id">{a.id}</span>
                  <SenderChip act={a} />
                  <span className="kb-dispatch__verb">{a.kind}</span>
                  <span className="kb-dispatch__arrow" aria-hidden="true">
                    to
                  </span>
                  <span className="kb-dispatch__target">{targetText(a)}</span>
                  <span className="kb-dispatch__age">{relativeAge(a.at, now)}</span>
                </div>
                {ans && (
                  <dl className="kb-dispatch__answers" data-testid="dispatch-needs-answers">
                    <dt>Tool</dt>
                    <dd data-testid="dispatch-needs-tool">{ans.tool}</dd>
                    {ans.question && (
                      <>
                        <dt>Question</dt>
                        <dd data-testid="dispatch-needs-question">{ans.question}</dd>
                      </>
                    )}
                  </dl>
                )}
                <pre className="kb-dispatch__text" data-testid="dispatch-needs-text" tabIndex={0} aria-label={`Text of ${a.id}`}>
                  {ans ? ans.args_scrubbed : text || "(no text)"}
                </pre>
                <p className="kb-dispatch__hint">
                  {ans ? "Scrubbed arguments as stored." : `Scrubbed text as stored, ${a.body?.len ?? 0} bytes.`} Nothing is sent until you approve.
                </p>
                <div className="kb-dispatch__btns">
                  <button
                    type="button"
                    className="kb-dispatch__btn kb-dispatch__btn--approve"
                    disabled={!canAct || busy || !reviewable}
                    onClick={() => onApprove(a.id)}
                    aria-label={`Approve ${a.id}`}
                  >
                    Approve
                  </button>
                  <button
                    type="button"
                    className="kb-dispatch__btn"
                    disabled={!canAct || busy}
                    onClick={() => onDeny(a.id)}
                    aria-label={`Deny ${a.id}`}
                  >
                    Deny
                  </button>
                </div>
                {err && (
                  <p className="kb-dispatch__err" role="alert" data-testid="dispatch-needs-error">
                    {err}
                  </p>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

export default NeedsYou;
