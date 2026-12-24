// TERMUI — a row of small vertical ticks, one per event (a tool call), oldest
// first and newest last. Only the last MAX_TICKS are drawn. Each tick names
// itself in its tooltip; the row as a whole is one image named by `label`.

import type { ReactElement } from "react";
import type { Tone } from "./tone";
import "./charts.css";

export interface Tick {
  id: string;
  label: string;
  tone?: Tone;
}

export interface TickTrailProps {
  /** Oldest first. */
  ticks: readonly Tick[];
  /** The accessible name, in words. */
  label: string;
}

export const MAX_TICKS = 24;
const TICK_W = 2;
const TICK_STEP = 4;
const TICK_H = 12;

export function TickTrail({ ticks, label }: TickTrailProps): ReactElement {
  const shown = ticks.length > MAX_TICKS ? ticks.slice(-MAX_TICKS) : ticks;
  // An empty trail keeps one tick's width so the row does not collapse.
  const w = Math.max(1, shown.length) * TICK_STEP - (TICK_STEP - TICK_W);
  return (
    <svg
      className="kb-chart kb-chart--ticks"
      role="img"
      aria-label={label}
      data-empty={shown.length === 0 ? "" : undefined}
      width={w}
      height={TICK_H}
      viewBox={`0 0 ${w} ${TICK_H}`}
      focusable="false"
    >
      {shown.map((t, i) => (
        <rect
          key={t.id}
          className="kb-chart__tick"
          data-tone={t.tone ?? "mute"}
          x={i * TICK_STEP}
          y="1"
          width={TICK_W}
          height={TICK_H - 2}
          rx="1"
        >
          <title>{t.label}</title>
        </rect>
      ))}
    </svg>
  );
}
