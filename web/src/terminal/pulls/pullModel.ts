// What a row says of the pull requests its agent opened: which of them, in which order, in which words.

import type { TermPull } from "../../api/generated/TermPull";
import type { TermPulls } from "../../api/generated/TermPulls";
import { finishedSince } from "../hub/activity";
import type { HubRow } from "../hub/termHub";
import { MAX_ASKED, pullKey, type PullStanding } from "./pullsApi";

/** One that is merged or closed is told for a day. */
export const ENDED_SHOWN_MS = 24 * 3_600_000;
/** So many of one terminal; the rest is a number. */
export const SHOWN = 3;

export interface PullView extends TermPull {
  /** Null while it is not known, or when no kb-code can tell. */
  standing: PullStanding | null;
}

export type PullTone = "bad" | "busy" | "good" | "quiet";

export const pullUrl = (p: TermPull): string => `https://github.com/${p.repo}/pull/${p.number}`;

/** The newest of each session, so that one with many does not keep out the others. */
export function toAsk(all: TermPulls | undefined): TermPull[] {
  const seen = new Set<string>();
  const out: TermPull[] = [];
  const per = all?.sessions.map((s) => [...s.pulls].reverse()) ?? [];
  const longest = Math.max(0, ...per.map((p) => p.length));
  for (let n = 0; n < longest; n += 1) {
    for (const pulls of per) {
      const p = pulls[n];
      if (p === undefined || seen.has(pullKey(p))) continue;
      seen.add(pullKey(p));
      out.push(p);
      if (out.length === MAX_ASKED) return out;
    }
  }
  return out;
}

const plural = (n: number): string => (n === 1 ? "check" : "checks");

/** Where it stands, in words that need no colour. */
export function pullWords(s: PullStanding): { words: string; tone: PullTone } {
  if (s.state !== "open") return { words: s.state, tone: "quiet" };
  const draft = s.draft ? "draft, " : "";
  const c = s.checks;
  if (c === undefined) return { words: `${draft}open`, tone: "quiet" };
  const total = c.passed + c.failed + c.running;
  if (total === 0) return { words: `${draft}no checks`, tone: "quiet" };
  if (c.failed > 0) {
    const still = c.running > 0 ? `, ${c.running} still running` : "";
    return { words: `${draft}${c.failed} of ${total} ${plural(total)} failed${still}`, tone: "bad" };
  }
  if (c.running > 0) return { words: `${draft}${c.passed} of ${total} ${plural(total)} done`, tone: "busy" };
  return { words: `${draft}${total === 1 ? "the check passed" : `all ${total} checks passed`}`, tone: "good" };
}

/** What can be asked of the agent: to merge it now, or once its checks have passed. `asked`: it was. */
export type MergeOffer = "now" | "green" | "asked";

/**
 * An agent at rest this long after its checks passed is not merging. GitHub's word that it did can take two minutes to
 * get here: kb-code keeps an answer for one, and the page asks once in another.
 */
export const RESTED_SECS = 180;

/** For how long the agent has done nothing, or null: it works, asks, or something of its own still runs. */
export function restedSecs(row: Pick<HubRow, "run" | "live" | "activity">, now: number): number | null {
  const ended = row.activity.background > 0 ? null : finishedSince(row.run, row.live, 0);
  return ended === null ? null : now / 1000 - ended;
}

export function mergeOffer(p: PullView, rested: number | null): MergeOffer | null {
  const s = p.standing;
  if (s === null || s.state !== "open" || s.draft) return null;
  const c = s.checks;
  if (p.asked === true) {
    // It was told to stop then, and the row says that they failed.
    if (c !== undefined && c.failed > 0) return null;
    const passed = c !== undefined && c.running === 0 && c.passed > 0;
    return passed && rested !== null && rested >= RESTED_SECS ? "now" : "asked";
  }
  if (c === undefined || c.failed > 0 || c.passed + c.running === 0) return null;
  return c.running > 0 ? "green" : "now";
}

/**
 * What the agent is told. One line: some terminals take no more. Its last command is how kb learns of the end
 * (`merged_pull`, crates/kb-core/src/sessions/checks.rs).
 */
export const mergeText = (p: TermPull): string =>
  `Merge pull request #${p.number} of ${p.repo} when all its checks have passed; while some still run, wait for them in the background. ` +
  `When it is merged, run: gh pr view ${p.number} -R ${p.repo} --json state,url. ` +
  "If a check fails or it cannot be merged, do not merge it and tell me why.";

/** An open one first; then what was merged or closed in the last day. Newest first in each. */
export function shownPulls(pulls: readonly PullView[], now: number): PullView[] {
  const open: PullView[] = [];
  const ended: PullView[] = [];
  const unknown: PullView[] = [];
  for (const p of [...pulls].reverse()) {
    if (p.standing === null) unknown.push(p);
    else if (p.standing.state === "open") open.push(p);
    else if (now - Date.parse(p.standing.updated_at) < ENDED_SHOWN_MS) ended.push(p);
  }
  // Of those nothing is known of, only the newest one can be the one at hand.
  return [...open, ...ended, ...(open.length + ended.length === 0 ? unknown.slice(0, 1) : [])];
}
