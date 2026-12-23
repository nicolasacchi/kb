// TERMUI — what the 44 px mini rail says about its own terminal, as a pure
// function of that terminal's hub row. No React, no DOM, no clock (the elapsed
// time is worded by the component from `since`). A fact the daemon did not
// report is null, so its block is not drawn at all.

import { toneForContext, type Tone } from "../../charts/tone";
import { RUN_LABEL, type RunState } from "../../hub/runState";
import type { HubRow } from "../../hub/termHub";

export interface MiniState {
  run: RunState;
  /** The visible state word. */
  word: string;
  /** Unix seconds the state began; null when unknown. */
  since: number | null;
  /** The harness is blocked on the operator: the block becomes the jump to the request. */
  needs: boolean;
}

export interface MiniContext {
  /** Whole percent, 0..100. */
  pct: number;
  /** The gauge's accessible name. */
  label: string;
  tone: Tone;
}

export interface MiniCost {
  /** Short enough for the strip: `$1.23`, `$123`, `$1.2k`. */
  text: string;
  /** Always the exact amount. */
  label: string;
}

export interface MiniBackground {
  count: number;
  label: string;
}

export interface MiniModel {
  state: MiniState;
  context: MiniContext | null;
  cost: MiniCost | null;
  background: MiniBackground | null;
}

function contextOf(pct: number | null): MiniContext | null {
  if (pct === null || !Number.isFinite(pct)) return null;
  const n = Math.round(Math.min(100, Math.max(0, pct)));
  return { pct: n, label: `Context ${n}%`, tone: toneForContext(n) };
}

function costText(usd: number): string {
  if (usd < 100) return `$${usd.toFixed(2)}`;
  if (usd < 1000) return `$${Math.round(usd)}`;
  if (usd < 10_000) return `$${(usd / 1000).toFixed(1)}k`;
  return `$${Math.round(usd / 1000)}k`;
}

function costOf(usd: number | null): MiniCost | null {
  if (usd === null || !Number.isFinite(usd) || usd < 0) return null;
  return { text: costText(usd), label: `Cost $${usd.toFixed(2)}` };
}

function backgroundOf(n: number): MiniBackground | null {
  if (!Number.isFinite(n) || n <= 0) return null;
  const count = Math.floor(n);
  if (count === 0) return null;
  return { count, label: count === 1 ? "1 background task" : `${count} background tasks` };
}

/** Null while the terminal is not in the list (nothing to say yet). */
export function miniModel(row: Pick<HubRow, "run" | "activity"> | undefined): MiniModel | null {
  if (row === undefined) return null;
  const a = row.activity;
  return {
    state: {
      run: row.run,
      word: RUN_LABEL[row.run],
      since: typeof a.since === "number" && a.since > 0 ? a.since : null,
      needs: row.run === "needs",
    },
    context: contextOf(a.contextPct),
    cost: costOf(a.costUsd),
    background: backgroundOf(a.background),
  };
}
