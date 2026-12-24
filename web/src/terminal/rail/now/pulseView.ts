// TERMUI — the pure model of the Now tab's graphic block. No React, no clock
// (the caller passes `nowUnix`), no fetching: every block is derived from data
// the tab already holds (the pulse history the app accumulated, the live-status
// row, the session card) and says how fresh it is. A block with no data is
// null, never a guessed zero, and every number handed to a chart is finite and
// not negative.

import type { LiveStatusRow } from "../../../api/generated/LiveStatusRow";
import type { SessionStats } from "../../../api/generated/SessionStats";
import type { SessionCard } from "../../../api/sessions";
import { compactNumber, groupedNumber } from "../../../lib/numberText";
import { humanizeDuration, relativeAge } from "../../../lib/time";
import type { StackedBarSegment, Tick } from "../../charts";
import { toneForContext, type Tone } from "../../charts/tone";
import { RUN_LABEL, RUN_STATES, type RunState } from "../../hub/runState";
import type { PulsePoint, PulseSeries, PulseSpan } from "../../pulse/pulseStore";
import { CAPTURE_FRESH, LIVE_FRESH } from "./nowModel";

export const PULSE_EMPTY = "Charts fill in as this session reports";

/** The ribbon shows at most this much history, and never a window narrower than the minimum (seconds). */
const WINDOW_MAX = 1800;
const WINDOW_MIN = 300;
/** A cost series shorter than this says nothing about an hourly rate (seconds). */
const RATE_MIN_SPAN = 60;
const NEAR_LIMIT = 90;

export interface ShareView {
  run: RunState;
  /** Whole percent of the observed time; the shares of one ribbon sum to 100. */
  pct: number;
  /** "working 64%": the key entry beside the state's swatch. */
  text: string;
}

export interface RibbonView {
  spans: readonly PulseSpan[];
  /** The window, unix seconds. */
  from: number;
  to: number;
  /** "last 30m". */
  window: string;
  /** The ribbon's key, in attention order. */
  shares: ShareView[];
  label: string;
  fresh: string;
}

export interface ContextView {
  /** 0 or above; the gauge clamps at 100. */
  pct: number;
  /** "42%", the gauge's centre. */
  inside: string;
  /** "Context 42%". */
  text: string;
  nearLimit: boolean;
  tone: Tone;
  label: string;
  /** Oldest first, two or more readings; null when there is no trend to draw. */
  spark: number[] | null;
  sparkLabel: string;
  fresh: string;
}

export interface CostView {
  /** "Cost $1.25". */
  text: string;
  spark: number[] | null;
  sparkLabel: string;
  /** "about $0.40 per hour", only for a series long enough that grew. */
  rate: string | null;
  fresh: string;
}

/** A bar segment plus its legend entry: `label` names the raw value (the bar's tooltip), `word` and `text` are the legend. */
export interface PulseSegment extends StackedBarSegment {
  word: string;
  text: string;
}

export interface BarView {
  segments: PulseSegment[];
  label: string;
  fresh: string;
}

export interface MeterView {
  id: string;
  /** The visible word left of the meter. */
  name: string;
  /** 0..100. */
  value: number;
  /** The visible reading right of the meter. */
  text: string;
  label: string;
  tone: Tone;
}

export interface TokensView extends BarView {
  cacheHit: MeterView | null;
}

export interface TurnsView {
  /** Mean, median and max turn time, each scaled to the longest. */
  meters: MeterView[];
  /** "12 turns · 48 tool calls". */
  counts: string;
  fresh: string;
}

export interface ToolsView {
  /** Oldest first. */
  ticks: Tick[];
  label: string;
  /** "Last tool started: Bash, 2m ago". */
  last: string;
  fresh: string;
}

export interface PulseView {
  ribbon: RibbonView | null;
  context: ContextView | null;
  cost: CostView | null;
  time: BarView | null;
  tokens: TokensView | null;
  turns: TurnsView | null;
  tools: ToolsView | null;
  /** Nothing at all to draw. */
  empty: boolean;
}

export interface PulseInput {
  pulse: PulseSeries | null;
  row: LiveStatusRow | null;
  card: SessionCard | null;
  nowUnix: number;
}

const NO_POINTS: readonly PulsePoint[] = [];

/** A number a chart may draw: finite and not negative, else null. */
function nonNeg(n: number | null | undefined): number | null {
  return typeof n === "number" && Number.isFinite(n) && n >= 0 ? n : null;
}

function duration(secs: number): string {
  return secs < 1 ? "0s" : humanizeDuration(secs * 1000);
}

/**
 * The freshness of a drawing made from the pulse history: the time it covers, and whose record it
 * is (the history lives in this browser's memory only).
 */
function seenHere(secs: number): string {
  return secs < 1 ? "seen by this browser" : `${duration(secs)}, as seen by this browser`;
}

function ago(unix: number, nowUnix: number): string {
  const a = relativeAge(unix, nowUnix * 1000);
  return a === "now" ? "just now" : `${a} ago`;
}

function money(v: number): string {
  return `$${v.toFixed(2)}`;
}

function plural(n: number, one: string, many: string): string {
  return `${groupedNumber(n)} ${n === 1 ? one : many}`;
}

function drawablePoint(p: PulsePoint): boolean {
  return Number.isFinite(p.t) && nonNeg(p.v) !== null;
}

/** The drawable points of a series; the same array when every point already is. */
function cleanPoints(points: readonly PulsePoint[] | undefined): readonly PulsePoint[] {
  if (!points) return NO_POINTS;
  return points.every(drawablePoint) ? points : points.filter(drawablePoint);
}

/** "42% to 61% over 12m" for a series of two or more points, else "". */
function trendWords(points: readonly PulsePoint[], word: (v: number) => string): string {
  const first = points[0];
  const last = points[points.length - 1];
  if (!first || !last || points.length < 2) return "";
  return `${word(first.v)} to ${word(last.v)} over ${duration(last.t - first.t)}`;
}

/**
 * Whole-percent shares of the observed time, in attention order, summing to
 * 100 by largest remainder. A state that was observed never reads 0%: it takes
 * one point from the largest share.
 */
function shareOut(secs: Readonly<Record<RunState, number>>, total: number): ShareView[] {
  const out: ShareView[] = [];
  const rest: number[] = [];
  let left = 100;
  for (const run of RUN_STATES) {
    const v = secs[run];
    if (!(v > 0)) continue;
    const exact = (v * 100) / total;
    const pct = Math.floor(exact);
    out.push({ run, pct, text: "" });
    rest.push(exact - pct);
    left -= pct;
  }
  for (; left > 0; left--) {
    let best = 0;
    for (let i = 1; i < rest.length; i++) if ((rest[i] ?? 0) > (rest[best] ?? 0)) best = i;
    const s = out[best];
    if (!s) break;
    s.pct += 1;
    rest[best] = -1;
  }
  for (const s of out) {
    if (s.pct > 0) continue;
    let big = s;
    for (const o of out) if (o.pct > big.pct) big = o;
    if (big.pct <= 1) break;
    big.pct -= 1;
    s.pct = 1;
  }
  for (const s of out) s.text = `${RUN_LABEL[s.run]} ${s.pct}%`;
  return out;
}

function buildRibbon(pulse: PulseSeries | null, nowUnix: number): RibbonView | null {
  if (!pulse || pulse.spans.length === 0 || !Number.isFinite(nowUnix)) return null;
  const to = nowUnix;
  let from = to - WINDOW_MAX;
  if (Number.isFinite(pulse.since) && pulse.since > from) from = pulse.since;
  if (to - from < WINDOW_MIN) from = to - WINDOW_MIN;
  const secs: Record<RunState, number> = { needs: 0, working: 0, stalled: 0, idle: 0, starting: 0, ended: 0 };
  let total = 0;
  for (const s of pulse.spans) {
    if (!Number.isFinite(s.from) || !Number.isFinite(s.to)) continue;
    const d = Math.min(to, s.to) - Math.max(from, s.from);
    if (d <= 0) continue;
    secs[s.run] += d;
    total += d;
  }
  if (total <= 0) return null;
  const shares = shareOut(secs, total);
  const window = `last ${duration(to - from)}`;
  return {
    spans: pulse.spans,
    from,
    to,
    window,
    shares,
    label: `Run state over the ${window}: ${shares.map((s) => s.text).join(", ")}`,
    fresh: seenHere(total),
  };
}

function buildContext(pulse: PulseSeries | null, row: LiveStatusRow | null, nowUnix: number): ContextView | null {
  const points = cleanPoints(pulse?.ctx);
  const seen = points[points.length - 1];
  const live = nonNeg(row?.status?.context_pct);
  const pct = live ?? seen?.v;
  if (pct === undefined) return null;
  const inside = `${Math.round(pct)}%`;
  const text = `Context ${inside}`;
  const nearLimit = pct >= NEAR_LIMIT;
  const trend = trendWords(points, (v) => `${Math.round(v)}%`);
  return {
    pct,
    inside,
    text,
    nearLimit,
    tone: toneForContext(pct),
    label: nearLimit ? `${text}, near the limit` : text,
    spark: trend !== "" ? points.map((p) => p.v) : null,
    sparkLabel: `Context trend, ${trend}`,
    fresh: live !== null || !seen ? LIVE_FRESH : `last reported ${ago(seen.t, nowUnix)}`,
  };
}

/** "about $0.40 per hour" from the first to the last point, when the series is long enough and grew. */
function costRate(points: readonly PulsePoint[]): string | null {
  const first = points[0];
  const last = points[points.length - 1];
  if (!first || !last) return null;
  const span = last.t - first.t;
  const grew = last.v - first.v;
  if (span < RATE_MIN_SPAN || !(grew > 0)) return null;
  const perHour = (grew / span) * 3600;
  return perHour < 0.01 ? "under $0.01 per hour" : `about ${money(perHour)} per hour`;
}

function buildCost(pulse: PulseSeries | null, row: LiveStatusRow | null, stats: SessionStats | null, nowUnix: number): CostView | null {
  const points = cleanPoints(pulse?.cost);
  const seen = points[points.length - 1];
  const live = nonNeg(row?.status?.cost_usd);
  const captured = live === null ? nonNeg(stats?.cost_usd) : null;
  const usd = live ?? captured ?? seen?.v;
  if (usd === undefined) return null;
  const trend = trendWords(points, money);
  return {
    text: `Cost ${money(usd)}`,
    spark: trend !== "" ? points.map((p) => p.v) : null,
    sparkLabel: `Cost trend, ${trend}`,
    rate: costRate(points),
    fresh: live !== null ? LIVE_FRESH : captured !== null || !seen ? CAPTURE_FRESH : `last reported ${ago(seen.t, nowUnix)}`,
  };
}

function segment(id: string, word: string, unit: string, value: number, tone: Tone, text: string): PulseSegment {
  return { id, label: `${word}${unit}`, value, tone, word, text };
}

function barLabel(title: string, segments: readonly PulseSegment[]): string {
  return `${title}: ${segments.map((s) => `${s.word} ${s.text}`).join(", ")}`;
}

function buildTime(stats: SessionStats | null): BarView | null {
  if (!stats) return null;
  const t = stats.time;
  const active = nonNeg(t.active_secs) ?? 0;
  const wait = nonNeg(t.wait_secs) ?? 0;
  const other = Math.max(0, (nonNeg(t.wall_secs) ?? 0) - active - wait);
  const segments: PulseSegment[] = [];
  if (active > 0) segments.push(segment("active", "Agent working", ", seconds", active, "ok", duration(active)));
  if (wait > 0) segments.push(segment("wait", "Waiting for you", ", seconds", wait, "warn", duration(wait)));
  if (other > 0) segments.push(segment("other", "Other", ", seconds", other, "mute", duration(other)));
  if (segments.length === 0) return null;
  return { segments, label: barLabel("Time split", segments), fresh: CAPTURE_FRESH };
}

function buildTokens(stats: SessionStats | null): TokensView | null {
  if (!stats) return null;
  const kinds: [string, string, number | null, Tone][] = [
    ["input", "Input", nonNeg(stats.input_tokens), "accent"],
    ["output", "Output", nonNeg(stats.output_tokens), "ok"],
    ["cache_read", "Cache read", nonNeg(stats.cache_read_tokens), "mute"],
    ["cache_write", "Cache write", nonNeg(stats.cache_write_tokens), "warn"],
  ];
  const segments: PulseSegment[] = [];
  for (const [id, word, v, tone] of kinds) {
    if (v !== null && v > 0) segments.push(segment(id, word, " tokens", v, tone, compactNumber(v)));
  }
  const ratio = nonNeg(stats.cache_hit_ratio);
  let cacheHit: MeterView | null = null;
  if (ratio !== null) {
    const value = Math.min(100, ratio * 100);
    const text = `${Math.round(value)}%`;
    cacheHit = { id: "cache_hit", name: "Cache hit", value, text, label: `Cache hit ${text}`, tone: "accent" };
  }
  if (segments.length === 0 && cacheHit === null) return null;
  return { segments, label: segments.length > 0 ? barLabel("Tokens", segments) : "Tokens: none counted", cacheHit, fresh: CAPTURE_FRESH };
}

function buildTurns(stats: SessionStats | null): TurnsView | null {
  if (!stats) return null;
  const t = stats.time;
  const timed: [string, string, number | null, Tone][] = [
    ["mean", "Mean", nonNeg(t.turn_mean_secs), "accent"],
    ["median", "Median", nonNeg(t.turn_median_secs), "accent"],
    ["max", "Max", nonNeg(t.turn_max_secs), "mute"],
  ];
  let longest = 0;
  for (const [, , v] of timed) if (v !== null && v > longest) longest = v;
  const meters: MeterView[] = [];
  if (longest > 0) {
    for (const [id, name, v, tone] of timed) {
      if (v === null) continue;
      const text = duration(v);
      // Multiply before dividing: whole seconds stay exact.
      meters.push({ id, name, value: (v * 100) / longest, text, label: `${name} turn ${text}`, tone });
    }
  }
  const turns = nonNeg(stats.turns) ?? 0;
  const tools = nonNeg(stats.tool_calls) ?? 0;
  if (meters.length === 0 && turns === 0 && tools === 0) return null;
  return {
    meters,
    counts: `${plural(turns, "turn", "turns")} · ${plural(tools, "tool call", "tool calls")}`,
    fresh: CAPTURE_FRESH,
  };
}

function buildTools(pulse: PulseSeries | null, nowUnix: number): ToolsView | null {
  const tools = pulse?.tools;
  if (!tools || tools.length === 0) return null;
  const ticks: Tick[] = [];
  const ids = new Set<string>();
  let newest: Tick | null = null;
  let oldest = nowUnix;
  for (let i = 0; i < tools.length; i++) {
    const t = tools[i];
    if (!t || t.name === "" || !Number.isFinite(t.at) || t.at <= 0) continue;
    let id = `${t.at}:${t.name}`;
    if (ids.has(id)) id = `${id}#${i}`;
    ids.add(id);
    newest = { id, label: `${t.name}, ${ago(t.at, nowUnix)}` };
    ticks.push(newest);
    if (t.at < oldest) oldest = t.at;
  }
  if (newest === null) return null;
  // The newest start stands out; the rest keep the trail's quiet default.
  newest.tone = "accent";
  return {
    ticks,
    label: `Tool trail, oldest first: ${plural(ticks.length, "tool start", "tool starts")}, latest ${newest.label}`,
    last: `Last tool started: ${newest.label}`,
    fresh: seenHere(nowUnix - oldest),
  };
}

/** Build the Now tab's graphic block. Each part is null when its source has nothing to show. */
export function buildPulseView(input: PulseInput): PulseView {
  const { pulse, row, nowUnix } = input;
  const lane = input.card?.stats;
  const stats = lane?.available && lane.stats ? lane.stats : null;
  const ribbon = buildRibbon(pulse, nowUnix);
  const context = buildContext(pulse, row, nowUnix);
  const cost = buildCost(pulse, row, stats, nowUnix);
  const time = buildTime(stats);
  const tokens = buildTokens(stats);
  const turns = buildTurns(stats);
  const tools = buildTools(pulse, nowUnix);
  return {
    ribbon,
    context,
    cost,
    time,
    tokens,
    turns,
    tools,
    empty: !(ribbon || context || cost || time || tokens || turns || tools),
  };
}
