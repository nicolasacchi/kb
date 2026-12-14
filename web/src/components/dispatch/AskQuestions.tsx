// DISP41 — the questions a Claude session is waiting on RIGHT NOW (an
// `AskUserQuestion` the ask hook recorded). Each is shown with who asked and one
// button per option; the operator's tap answers their own session (free: no
// consent card). One question = one tap; several questions = pick one option
// each, then send. Free text and multi-select are not offered (the native
// dialog in the terminal still takes them). Nothing is optimistic: the card
// leaves when the `dispatch.updated` re-read says the question is no longer
// queued, and a stale tap shows the daemon's own refusal.
//
// An AGENT's answer to a question is an ordinary consent card in Needs you
// (kind `answer`); this component never shows those.

import { useState } from "react";
import type { DispatchAct } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import { relativeAge } from "../../lib/time";
import { SenderChip } from "./SenderChip";

export interface AskQuestionsProps {
  acts: DispatchAct[];
  /** False when the caller cannot use the operator routes (terminal tier not admitted). */
  canAct: boolean;
  actions: DispatchActions;
  /** One exact label per question, in order. */
  onAnswer: (id: string, options: string[]) => void;
  now?: number;
}

/** The question rows still waiting for an answer, oldest first. */
export function openQuestions(acts: readonly DispatchAct[]): DispatchAct[] {
  return acts
    .filter((a) => a.kind === "ask" && a.question !== undefined && a.question.questions.length > 0 && a.state === "queued")
    .slice()
    .sort((a, b) => a.at - b.at || a.seq - b.seq);
}

function QuestionCard({ a, canAct, actions, onAnswer, now }: Omit<AskQuestionsProps, "acts"> & { a: DispatchAct; now: number }) {
  const questions = a.question?.questions ?? [];
  const [picked, setPicked] = useState<(string | null)[]>(() => questions.map(() => null));
  const key = `answer:${a.id}`;
  const busy = actions.busy(key);
  const err = actions.error(key);
  const single = questions.length === 1;
  const off = !canAct || busy;
  const ready = picked.every((p) => p !== null);

  return (
    <li className="kb-dispatch__need" data-testid="dispatch-question" data-act-id={a.id}>
      <div className="kb-dispatch__need-head">
        <span className="kb-dispatch__id">{a.id}</span>
        <SenderChip act={a} />
        <span className="kb-dispatch__verb">asks</span>
        <span className="kb-dispatch__age">{relativeAge(a.at, now)}</span>
      </div>
      {questions.map((q, qi) => (
        <div key={qi} className="kb-dispatch__answers" data-testid="dispatch-question-item">
          {q.header && <p className="kb-dispatch__hint">{q.header}</p>}
          <p data-testid="dispatch-question-text">{q.question}</p>
          <div className="kb-dispatch__btns">
            {q.options.map((label) => (
              <button
                key={label}
                type="button"
                className={`kb-dispatch__btn${picked[qi] === label ? " kb-dispatch__btn--approve" : ""}`}
                disabled={off}
                aria-pressed={single ? undefined : picked[qi] === label}
                aria-label={`Answer ${a.id}: ${label}`}
                onClick={() => {
                  if (single) {
                    onAnswer(a.id, [label]);
                  } else {
                    setPicked((p) => p.map((v, i) => (i === qi ? label : v)));
                  }
                }}
              >
                {label}
              </button>
            ))}
          </div>
        </div>
      ))}
      {!single && (
        <div className="kb-dispatch__btns">
          <button
            type="button"
            className="kb-dispatch__btn kb-dispatch__btn--approve"
            disabled={off || !ready}
            aria-label={`Send answers to ${a.id}`}
            onClick={() => onAnswer(a.id, picked as string[])}
          >
            Send answers
          </button>
        </div>
      )}
      <p className="kb-dispatch__hint">
        The session is waiting at its terminal for this answer. If nobody answers in a few seconds its own dialog
        appears instead. Free text is not supported here.
      </p>
      {err && (
        <p className="kb-dispatch__err" role="alert" data-testid="dispatch-question-error">
          {err}
        </p>
      )}
    </li>
  );
}

export function AskQuestions({ acts, canAct, actions, onAnswer, now }: AskQuestionsProps) {
  const open = openQuestions(acts);
  // Nothing to answer: no section at all (the Needs-you section keeps its own empty line).
  if (open.length === 0) return null;
  const tick = now ?? Date.now();
  return (
    <section className="kb-dispatch__needs" aria-labelledby="kb-dispatch-asks-h" data-testid="dispatch-questions">
      <h2 id="kb-dispatch-asks-h" className="kb-dispatch__h2">
        Questions for you <span className="kb-dispatch__count">{open.length}</span>
      </h2>
      <ul className="kb-dispatch__needs-list">
        {open.map((a) => (
          <QuestionCard key={a.id} a={a} canAct={canAct} actions={actions} onAnswer={onAnswer} now={tick} />
        ))}
      </ul>
    </section>
  );
}

export default AskQuestions;
