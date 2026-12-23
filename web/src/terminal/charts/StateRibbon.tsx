// TERMUI — a time strip of run states: one rect per span between `from` and
// `to` (unix seconds), clipped to that window, with the gaps left as the empty
// track (no data is not a state). It draws only the spans it is given; it
// never infers one. Captions (the window's ends) are the caller's.

import type { ReactElement } from "react";
import { humanizeDuration } from "../../lib/time";
import { RUN_LABEL, type RunState } from "../hub/runState";
import { ribbonRects, round2 } from "./geometry";
import "./charts.css";

export interface StateRibbonSpan {
  run: RunState;
  /** Unix seconds. */
  from: number;
  to: number;
}

export interface StateRibbonProps {
  spans: readonly StateRibbonSpan[];
  /** The window, unix seconds. */
  from: number;
  to: number;
  /** The accessible name, in words. */
  label: string;
}

/** The strip's width and height in viewBox units; CSS stretches it to its container. */
const RIBBON_W = 240;
const RIBBON_H = 8;

/** "working, 4m": the state's word and how long the whole span lasted (not just the part in view). */
function spanTitle(span: StateRibbonSpan): string {
  const took = humanizeDuration((span.to - span.from) * 1000);
  return took ? `${RUN_LABEL[span.run]}, ${took}` : RUN_LABEL[span.run];
}

export function StateRibbon({ spans, from, to, label }: StateRibbonProps): ReactElement {
  const rects = ribbonRects(spans, from, to, RIBBON_W);
  return (
    <svg
      className="kb-chart kb-chart--ribbon"
      role="img"
      aria-label={label}
      data-empty={rects.length === 0 ? "" : undefined}
      viewBox={`0 0 ${RIBBON_W} ${RIBBON_H}`}
      preserveAspectRatio="none"
      focusable="false"
    >
      <rect className="kb-chart__track" x="0" y="0" width={RIBBON_W} height={RIBBON_H} />
      {rects.map((r) => {
        const span = spans[r.index];
        if (!span) return null;
        return (
          <rect
            key={r.index}
            className="kb-chart__seg"
            data-run={span.run}
            x={round2(r.x)}
            y="0"
            width={round2(r.width)}
            height={RIBBON_H}
          >
            <title>{spanTitle(span)}</title>
          </rect>
        );
      })}
    </svg>
  );
}
