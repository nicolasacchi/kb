// TERMUI — the run-state pill: mark + word + elapsed time in state. The word is
// always part of the accessible name (compact only hides it visually) and the
// mark is hidden from assistive tech, so a state is announced exactly once:
// "<word>" or "<word>, <elapsed>". Reads no clock: the caller passes `now`.
import type { ReactElement, ReactNode } from "react";
import { StateMark } from "@kb/ui/StateMark";
import { relativeAge } from "../../lib/time";
import { RUN_LABEL, type RunState } from "./runState";
import "./runBadge.css";

export interface RunBadgeProps {
  run: RunState;
  /** Unix seconds the state began. The elapsed time shows only with `now`. */
  since?: number | null;
  /** Epoch milliseconds, the caller's clock tick. */
  now?: number;
  /** Mark and elapsed time only; the word stays for assistive tech. */
  compact?: boolean;
  className?: string;
  /** The elapsed time, drawn by a caller that has its own clock for it; `since` and `now` are then not needed. */
  age?: ReactNode;
}

/** The elapsed time as the badge says it; nothing while the start or the time is not known. */
export function RunAge({ since, now }: Pick<RunBadgeProps, "since" | "now">): ReactElement | null {
  const age = typeof since === "number" && since > 0 && now !== undefined ? relativeAge(since, now) : "";
  if (age === "") return null;
  return (
    <>
      <span className="kb-runbadge__sr">, </span>
      <span className="kb-runbadge__age">{age}</span>
    </>
  );
}

export function RunBadge({ run, since, now, compact = false, className, age }: RunBadgeProps): ReactElement {
  return (
    <span
      className={`kb-runbadge${compact ? " kb-runbadge--compact" : ""}${className ? ` ${className}` : ""}`}
      data-run={run}
      data-testid="run-badge"
    >
      <StateMark state={run} decorative />
      <span className={compact ? "kb-runbadge__sr" : "kb-runbadge__word"}>{RUN_LABEL[run]}</span>
      {age === undefined ? <RunAge since={since} now={now} /> : age}
    </span>
  );
}
