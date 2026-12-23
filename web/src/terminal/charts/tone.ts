// TERMUI — the chart kit's colour vocabulary. A tone is a NAME; the token it
// maps to lives only in charts.css (through `data-tone`), so no component ever
// holds a colour.

export type Tone = "accent" | "ok" | "warn" | "err" | "mute";

/** The tone of a context-window reading: calm below 70 %, a warning below 90 %, an error from there. */
export function toneForContext(pct: number | null): Tone {
  if (pct === null || !Number.isFinite(pct) || pct < 70) return "accent";
  return pct < 90 ? "warn" : "err";
}
