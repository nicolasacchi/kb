// TERMUI — the terminal surfaces' chart kit: small hand-rolled SVG marks, no
// chart library. Every chart is named in words (`label`), takes its colour
// from a tone or a run state through charts.css, and draws only the numbers it
// is handed (no fetching, no clock, no terminal bytes).

export { type Tone, toneForContext } from "./tone";
export { Meter, type MeterProps } from "./Meter";
export { RingGauge, type RingGaugeProps } from "./RingGauge";
export { Sparkline, type SparklineProps } from "./Sparkline";
export { StackedBar, type StackedBarProps, type StackedBarSegment } from "./StackedBar";
export { StateRibbon, type StateRibbonProps, type StateRibbonSpan } from "./StateRibbon";
export { TickTrail, type TickTrailProps, type Tick } from "./TickTrail";
export { RunTally, type RunTallyProps } from "./RunTally";
