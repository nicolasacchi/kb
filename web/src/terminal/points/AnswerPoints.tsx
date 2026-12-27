// Under an answer that ends with points to choose from: one button for each, and the sentence that asks for them. It is
// written where the reader writes, never sent: they can add to it, and they press Enter.

import { useMemo, useState, type ReactElement } from "react";
import { langOf, pointsOf, sentence, type Point } from "./points";
import "./points.css";

export interface AnswerPointsProps {
  answer: string;
  /** Put this where the next message is written. */
  onWrite: (text: string) => void;
  /** Write points down as ideas of the project, for later. Absent: the project is not known. */
  onKeep?: (points: readonly Point[]) => void;
}

/** A press must not move the focus: with direct typing the soft keyboard would drop. */
const keepFocus = {
  onPointerDown: (e: { preventDefault(): void }) => e.preventDefault(),
  onMouseDown: (e: { preventDefault(): void }) => e.preventDefault(),
};

export function AnswerPoints({ answer, onWrite, onKeep }: AnswerPointsProps): ReactElement | null {
  const points = useMemo(() => pointsOf(answer), [answer]);
  const lang = useMemo(() => langOf(answer), [answer]);
  const [chosen, setChosen] = useState<ReadonlySet<string>>(new Set());
  const [parallel, setParallel] = useState(true);
  if (points.length === 0) return null;
  // In the order of the answer, whatever the order of the presses.
  const labels = points.map((p) => p.label).filter((l) => chosen.has(l));

  const toggle = (label: string): void => {
    const next = new Set(chosen);
    if (!next.delete(label)) next.add(label);
    setChosen(next);
  };
  const write = (which: readonly string[] | null): void => {
    onWrite(sentence(lang, which, parallel));
    setChosen(new Set());
  };

  return (
    <div className="kb-points" role="group" aria-label="Points of the answer" data-testid="answer-points">
      {points.map((p) => (
        <button
          key={p.label}
          type="button"
          className={`kb-points__point${chosen.has(p.label) ? " kb-points__point--on" : ""}`}
          data-testid={`answer-point-${p.label}`}
          aria-pressed={chosen.has(p.label)}
          aria-label={`${p.label}: ${p.text}`}
          title={p.text}
          {...keepFocus}
          onClick={() => toggle(p.label)}
        >
          {p.label}
        </button>
      ))}
      <button type="button" className="kb-points__go" data-testid="answer-points-write" {...keepFocus} onClick={() => write(labels.length === 0 || labels.length === points.length ? null : labels)}>
        {labels.length === 0 || labels.length === points.length ? "Write: all of them" : `Write: ${labels.join(", ")}`}
      </button>
      {labels.length === 1 ? null : (
        <label className="kb-points__how">
          <input type="checkbox" data-testid="answer-points-parallel" checked={parallel} onChange={(e) => setParallel(e.target.checked)} />
          in parallel
        </label>
      )}
      {onKeep !== undefined ? (
        <button
          type="button"
          className="kb-points__go"
          data-testid="answer-points-keep"
          title="Put them on the Ideas page, to start later"
          {...keepFocus}
          onClick={() => {
            onKeep(labels.length === 0 ? points : points.filter((p) => chosen.has(p.label)));
            setChosen(new Set());
          }}
        >
          {labels.length === 0 ? "Keep all as ideas" : labels.length === 1 ? "Keep as an idea" : "Keep as ideas"}
        </button>
      ) : null}
    </div>
  );
}
