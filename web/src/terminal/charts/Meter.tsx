// TERMUI — a thin horizontal meter for one 0..100 reading (context use, a
// quota). The fill is clamped; an unknown reading is an empty track, never a
// guessed zero. The words are the caller's `label`; a meter whose words are
// already written beside it is `decorative` and hidden from assistive tech.

import type { ReactElement } from "react";
import { clampPct } from "./geometry";
import type { Tone } from "./tone";
import "./charts.css";

export type MeterProps = {
  /** 0..100, or null when the reading is unknown. */
  value: number | null;
  tone?: Tone;
  className?: string;
} & (
  | {
      /** The accessible name, in words (for example "Context 64%"). */
      label: string;
      decorative?: false;
    }
  | { decorative: true; label?: undefined }
);

export function Meter({ value, label, decorative = false, tone = "accent", className }: MeterProps): ReactElement {
  const empty = value === null || !Number.isFinite(value);
  return (
    <svg
      className={className ? `kb-chart kb-chart--meter ${className}` : "kb-chart kb-chart--meter"}
      {...(decorative ? { "aria-hidden": true } : { role: "img", "aria-label": label })}
      data-tone={tone}
      data-empty={empty ? "" : undefined}
      viewBox="0 0 100 4"
      preserveAspectRatio="none"
      focusable="false"
    >
      <rect className="kb-chart__track" x="0" y="0" width="100" height="4" />
      {!empty && <rect className="kb-chart__fill" x="0" y="0" width={clampPct(value)} height="4" />}
    </svg>
  );
}
