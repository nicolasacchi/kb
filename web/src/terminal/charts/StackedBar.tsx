// TERMUI — one bar split into proportional segments (where the tokens or the
// cost went). A segment with nothing in it is dropped, from the bar and from
// the legend alike; nothing at all is an empty track. The track is drawn ONLY
// then: under segments the gaps show the surface, so a quiet segment is read
// against the surface and never against a track of a similar grey. A segment
// is never told apart by tone alone: its label rides in its tooltip and in
// the legend.

import type { ReactElement } from "react";
import { BAR_GAP, BAR_H, BAR_W, barSegments, round2 } from "./geometry";
import type { Tone } from "./tone";
import "./charts.css";

export interface StackedBarSegment {
  id: string;
  label: string;
  value: number;
  tone: Tone;
}

export interface StackedBarProps {
  segments: readonly StackedBarSegment[];
  /** The accessible name of the bar, in words. */
  label: string;
  /** Lists `swatch label value` for every drawn segment under the bar. */
  legend?: boolean;
}

const NUM = new Intl.NumberFormat("en-US", { maximumFractionDigits: 2 });

export function StackedBar({ segments, label, legend = false }: StackedBarProps): ReactElement {
  const slices = barSegments(
    segments.map((s) => s.value),
    BAR_W,
    BAR_GAP,
  );
  return (
    <div className="kb-chart kb-chart--stack" data-empty={slices.length === 0 ? "" : undefined}>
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
          const seg = segments[sl.index];
          if (!seg) return null;
          return (
            <rect
              key={seg.id}
              className="kb-chart__seg"
              data-tone={seg.tone}
              x={round2(sl.x)}
              y="0"
              width={round2(sl.width)}
              height={BAR_H}
            >
              <title>{`${seg.label}: ${NUM.format(seg.value)}`}</title>
            </rect>
          );
        })}
      </svg>
      {legend && slices.length > 0 && (
        <ul className="kb-chart__legend">
          {slices.map((sl) => {
            const seg = segments[sl.index];
            if (!seg) return null;
            return (
              <li key={seg.id} className="kb-chart__entry" data-tone={seg.tone}>
                <span className="kb-chart__swatch" aria-hidden="true" />
                <span className="kb-chart__word">{seg.label}</span>{" "}
                <span className="kb-chart__count">{NUM.format(seg.value)}</span>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
