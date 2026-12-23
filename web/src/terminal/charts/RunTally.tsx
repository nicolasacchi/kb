// TERMUI — how many terminals are in each run state: a segmented bar plus a
// legend of `mark word count`, both in RUN_STATES (attention) order and both
// listing only the states that have terminals. The counts are the caller's
// (from the daemon's rows); this only draws them. With `onPick` the legend
// entries are toggle buttons (a filter); without it they are plain text.
// The track is drawn ONLY for an all-zero tally: a bar of nothing but ended
// terminals must not read as the empty track.

import type { ReactElement } from "react";
import { StateMark } from "@kb/ui/StateMark";
import { RUN_LABEL, RUN_STATES, type RunState } from "../hub/runState";
import { BAR_GAP, BAR_H, BAR_W, barSegments, round2 } from "./geometry";
import "./charts.css";

export interface RunTallyProps {
  counts: Readonly<Record<RunState, number>>;
  /** The accessible name of the bar, in words. */
  label?: string;
  /** The state currently picked as a filter, if any. */
  picked?: RunState | null;
  onPick?: (run: RunState) => void;
}

const DEFAULT_LABEL = "Terminals by state";

export function RunTally({ counts, label = DEFAULT_LABEL, picked = null, onPick }: RunTallyProps): ReactElement {
  const slices = barSegments(
    RUN_STATES.map((run) => counts[run]),
    BAR_W,
    BAR_GAP,
  );
  return (
    <div className="kb-chart kb-chart--tally" data-empty={slices.length === 0 ? "" : undefined}>
      <svg
        className="kb-chart__bar"
        role="img"
        aria-label={label}
        viewBox={`0 0 ${BAR_W} ${BAR_H}`}
        preserveAspectRatio="none"
        focusable="false"
      >
        {slices.length === 0 && <rect className="kb-chart__track" x="0" y="0" width={BAR_W} height={BAR_H} />}
        {slices.map((sl) => {
          const run = RUN_STATES[sl.index];
          if (!run) return null;
          return (
            <rect
              key={run}
              className="kb-chart__seg"
              data-run={run}
              x={round2(sl.x)}
              y="0"
              width={round2(sl.width)}
              height={BAR_H}
            >
              <title>{`${RUN_LABEL[run]}: ${counts[run]}`}</title>
            </rect>
          );
        })}
      </svg>
      {slices.length > 0 && (
        <ul className="kb-chart__legend">
          {slices.map((sl) => {
            const run = RUN_STATES[sl.index];
            if (!run) return null;
            // The mark is the shape, the word beside it is the name: one announcement, not two.
            const body = (
              <>
                <span className="kb-chart__mark" aria-hidden="true">
                  <StateMark state={run} size="sm" />
                </span>
                <span className="kb-chart__word">{RUN_LABEL[run]}</span>{" "}
                <span className="kb-chart__count">{counts[run]}</span>
              </>
            );
            return (
              <li key={run}>
                {onPick ? (
                  <button
                    type="button"
                    className="kb-chart__entry kb-chart__pick"
                    data-run={run}
                    aria-pressed={picked === run}
                    onClick={() => onPick(run)}
                  >
                    {body}
                  </button>
                ) : (
                  <span className="kb-chart__entry" data-run={run}>
                    {body}
                  </span>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
