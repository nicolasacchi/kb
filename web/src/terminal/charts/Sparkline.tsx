// TERMUI — a small trend line with a dot on the latest point. Fewer than two
// readings is a flat baseline (no trend to claim); a series that never moves
// is a centred flat line. Fixed pixel size: it sits inline beside a number.

import type { ReactElement } from "react";
import { round2, sizeOr, sparkPoints } from "./geometry";
import type { Tone } from "./tone";
import "./charts.css";

export interface SparklineProps {
  /** Oldest first. Non-finite readings are skipped. */
  values: readonly number[];
  /** The accessible name, in words. */
  label: string;
  width?: number;
  height?: number;
  tone?: Tone;
  /** Scale bounds; each defaults to the data's own. */
  min?: number;
  max?: number;
}

const DEFAULT_WIDTH = 96;
const DEFAULT_HEIGHT = 24;
/** Room around the plot so the end dot and the line's caps are never cut off. */
const INSET = 2;
const DOT_R = 2;

export function Sparkline({ values, label, width, height, tone = "accent", min, max }: SparklineProps): ReactElement {
  const w = sizeOr(width, DEFAULT_WIDTH);
  const h = sizeOr(height, DEFAULT_HEIGHT);
  const pts = sparkPoints(values, w - 2 * INSET, h - 2 * INSET, min, max);
  const last = pts[pts.length - 1];
  const trend = pts.length >= 2 && last !== undefined;
  return (
    <svg
      className="kb-chart kb-chart--spark"
      role="img"
      aria-label={label}
      data-tone={tone}
      data-empty={trend ? undefined : ""}
      width={w}
      height={h}
      viewBox={`0 0 ${w} ${h}`}
      focusable="false"
    >
      {trend ? (
        <g transform={`translate(${INSET} ${INSET})`}>
          <polyline className="kb-chart__line" points={pts.map((p) => `${round2(p.x)},${round2(p.y)}`).join(" ")} />
          <circle className="kb-chart__dot" cx={round2(last.x)} cy={round2(last.y)} r={DOT_R} />
        </g>
      ) : (
        <line className="kb-chart__base" x1="0" y1={h - 1} x2={w} y2={h - 1} />
      )}
    </svg>
  );
}
