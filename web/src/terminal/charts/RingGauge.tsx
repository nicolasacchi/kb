// TERMUI — a ring whose arc length is one 0..100 reading, with the caller's
// text (the percent, say) centred inside. An unknown reading draws the track
// only. The ring is one image named by `label`; the centred text is its
// visible copy, not a second announcement.

import type { ReactElement, ReactNode } from "react";
import { ringDash, round2, sizeOr } from "./geometry";
import type { Tone } from "./tone";
import "./charts.css";

export interface RingGaugeProps {
  /** 0..100, or null when the reading is unknown. */
  value: number | null;
  /** The accessible name, in words. */
  label: string;
  /** Outer diameter in px. */
  size?: number;
  tone?: Tone;
  children?: ReactNode;
}

const DEFAULT_SIZE = 40;

export function RingGauge({ value, label, size, tone = "accent", children }: RingGaugeProps): ReactElement {
  const d = sizeOr(size, DEFAULT_SIZE);
  const stroke = Math.max(2, Math.round(d / 12));
  const c = d / 2;
  const r = (d - stroke) / 2;
  const { dash, gap } = ringDash(value, r);
  const empty = value === null || !Number.isFinite(value);
  return (
    <span
      className="kb-chart kb-chart--ring"
      role="img"
      aria-label={label}
      data-tone={tone}
      data-empty={empty ? "" : undefined}
    >
      <svg width={d} height={d} viewBox={`0 0 ${d} ${d}`} aria-hidden="true" focusable="false">
        <circle className="kb-chart__ring-track" cx={c} cy={c} r={r} strokeWidth={stroke} />
        {dash > 0 && (
          // Starts at 12 o'clock and runs clockwise.
          <circle
            className="kb-chart__ring-arc"
            cx={c}
            cy={c}
            r={r}
            strokeWidth={stroke}
            strokeDasharray={`${round2(dash)} ${round2(gap)}`}
            transform={`rotate(-90 ${c} ${c})`}
          />
        )}
      </svg>
      {children != null && (
        <span className="kb-chart__ring-in" aria-hidden="true">
          {children}
        </span>
      )}
    </span>
  );
}
