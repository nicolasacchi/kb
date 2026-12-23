// TERMUI — the coordinate maths of the chart kit. Pure: no React, no DOM, no
// clock. Every function returns finite numbers for ANY input: a NaN or an
// infinite value, size or window bound is ignored, never drawn, so no caller
// can put NaN into an SVG attribute.

/** A point in SVG user units, y growing downwards. */
export interface Point {
  x: number;
  y: number;
}

/** One drawn piece of a horizontal strip; `index` is its position in the input array. */
export interface Slice {
  index: number;
  x: number;
  width: number;
}

export interface RingDash {
  circumference: number;
  /** Stroked length of the arc. */
  dash: number;
  /** The rest of the circle, so `dash gap` is a full `stroke-dasharray`. */
  gap: number;
}

/** The thinnest slice a strip draws, in user units: a short span or a small share stays visible. */
export const MIN_SLICE = 1;

/** A stacked bar's viewBox (CSS stretches it to its container) and the gap between its segments. */
export const BAR_W = 240;
export const BAR_H = 6;
export const BAR_GAP = 1.5;

/** A usable length: finite and positive, else 0. */
function len(n: number): number {
  return Number.isFinite(n) && n > 0 ? n : 0;
}

/** A value a bar can draw: finite and above zero. */
function drawable(v: number): boolean {
  return Number.isFinite(v) && v > 0;
}

/** A pixel size from a prop: finite and positive, else the fallback. */
export function sizeOr(n: number | undefined, fallback: number): number {
  return n !== undefined && Number.isFinite(n) && n > 0 ? n : fallback;
}

/** Two decimals: short attributes, no float noise. */
export function round2(n: number): number {
  return Math.round(n * 100) / 100;
}

/** A percentage clamped to 0..100; null, NaN and the infinities are 0. */
export function clampPct(value: number | null | undefined): number {
  if (value == null || !Number.isFinite(value)) return 0;
  return Math.min(100, Math.max(0, value));
}

/**
 * The points of a line over `values` in a `w` x `h` box: x spreads the points
 * evenly from 0 to `w`, y maps `min..max` (default: the data range) bottom to
 * top and clamps anything outside it. Non-finite values are skipped. A zero
 * range sits on the middle line. A single point sits at the right edge.
 */
export function sparkPoints(values: readonly number[], w: number, h: number, min?: number, max?: number): Point[] {
  const width = len(w);
  const height = len(h);
  let lo = Infinity;
  let hi = -Infinity;
  let n = 0;
  for (const v of values) {
    if (!Number.isFinite(v)) continue;
    n += 1;
    if (v < lo) lo = v;
    if (v > hi) hi = v;
  }
  if (n === 0) return [];
  if (min !== undefined && Number.isFinite(min)) lo = min;
  if (max !== undefined && Number.isFinite(max)) hi = max;
  const range = hi - lo;
  const scaled = Number.isFinite(range) && range > 0;
  const step = n > 1 ? width / (n - 1) : 0;
  const out: Point[] = [];
  for (const v of values) {
    if (!Number.isFinite(v)) continue;
    const t = scaled ? Math.min(1, Math.max(0, (v - lo) / range)) : 0.5;
    out.push({ x: n > 1 ? out.length * step : width, y: height - t * height });
  }
  return out;
}

/** The dash pattern that strokes `value` percent of a circle of `radius`. */
export function ringDash(value: number | null, radius: number): RingDash {
  const circumference = 2 * Math.PI * len(radius);
  const dash = (clampPct(value) / 100) * circumference;
  return { circumference, dash, gap: circumference - dash };
}

/**
 * Spans on a time strip `from..to` drawn `width` units wide. A span is clipped
 * to the window; one wholly outside it, of no length, or with a non-finite
 * bound is dropped. A span thinner than MIN_SLICE draws MIN_SLICE, kept inside
 * the right edge. An empty or inverted window draws nothing.
 */
export function ribbonRects(
  spans: readonly { from: number; to: number }[],
  from: number,
  to: number,
  width: number,
): Slice[] {
  const total = len(width);
  const win = to - from;
  if (!Number.isFinite(from) || !Number.isFinite(to) || !Number.isFinite(win) || win <= 0 || total === 0) return [];
  const floor = Math.min(MIN_SLICE, total);
  const out: Slice[] = [];
  for (let index = 0; index < spans.length; index++) {
    const s = spans[index];
    if (!s || !Number.isFinite(s.from) || !Number.isFinite(s.to)) continue;
    const a = Math.max(from, s.from);
    const b = Math.min(to, s.to);
    if (b <= a) continue;
    // Multiply before dividing: whole seconds on a whole-unit strip stay exact.
    const w = Math.max(floor, ((b - a) * total) / win);
    out.push({ index, x: Math.min(((a - from) * total) / win, total - w), width: w });
  }
  return out;
}

/**
 * Segments of a stacked bar `width` units wide, in input order, each as wide as
 * its share of the total. Zero, negative and non-finite values are dropped; a
 * zero total draws nothing. `gap` units separate neighbours. A share thinner
 * than MIN_SLICE draws MIN_SLICE and the others split what is left, so the
 * segments and gaps always add up to `width`. When the bar is too narrow for
 * that (fewer units than segments) it falls back to plain shares with no gap.
 */
export function barSegments(values: readonly number[], width: number, gap = 0): Slice[] {
  const full = len(width);
  let total = 0;
  let n = 0;
  for (const v of values) {
    if (!drawable(v)) continue;
    total += v;
    n += 1;
  }
  if (n === 0 || full === 0 || !Number.isFinite(total)) return [];

  let between = len(gap);
  let avail = full - between * (n - 1);
  const floored = avail >= n * MIN_SLICE;
  if (!floored) {
    between = 0;
    avail = full;
  }
  // Values under `cut` are pinned to the floor; the rest are scaled by `scale`.
  // Pinning one share shrinks the others, which can push another under the
  // floor, so repeat until no new share is pinned (at most n rounds).
  let cut = 0;
  let scale = avail / total;
  let pinned = 0;
  while (floored) {
    const next = MIN_SLICE / scale;
    let under = 0;
    let free = 0;
    for (const v of values) {
      if (!drawable(v)) continue;
      if (v < next) under += 1;
      else free += v;
    }
    if (under <= pinned || free <= 0) break;
    cut = next;
    pinned = under;
    scale = (avail - under * MIN_SLICE) / free;
  }

  const out: Slice[] = [];
  let x = 0;
  for (let index = 0; index < values.length; index++) {
    const v = values[index];
    if (v === undefined || !drawable(v)) continue;
    const w = v < cut ? MIN_SLICE : v * scale;
    out.push({ index, x, width: w });
    x += w + between;
  }
  // The last segment ends exactly on the edge (no float drift past it).
  const last = out[out.length - 1];
  if (last && full > last.x) last.width = full - last.x;
  return out;
}
