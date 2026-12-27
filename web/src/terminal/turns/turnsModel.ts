// The queue of heavy jobs in words. Pure: the order is the daemon's (those that run, then those that
// wait, the next one first).

import type { TermTurn } from "../../api/generated/TermTurn";
import { TermsApiError } from "../../api/terms";
import { formatIdle } from "../pause/pauseCopy";
import { isTooOld } from "./turnsApi";

export const jobName = (t: TermTurn): string => (t.folder === "" ? t.name : `${t.name} (${t.folder})`);

/** How long it is in its state. The page's clock ticks twice a minute, so it does not count seconds. */
export function lasting(t: TermTurn, nowMs: number): string {
  const secs = Math.floor(nowMs / 1000) - t.since_unix;
  return secs < 60 ? "less than a minute" : formatIdle(secs);
}

/** "cargo test (kb) runs, 4 min. 2 wait." */
export function queueLine(turns: readonly TermTurn[], nowMs: number): string {
  const running = turns.filter((t) => t.state === "running");
  const waiting = turns.length - running.length;
  const [first] = running;
  const parts: string[] = [];
  if (first !== undefined) {
    const more = running.length - 1;
    parts.push(more === 0 ? `${jobName(first)} runs, ${lasting(first, nowMs)}.` : `${jobName(first)} and ${more} more run.`);
  }
  if (waiting > 0) parts.push(waiting === 1 ? "1 waits." : `${waiting} wait.`);
  return parts.join(" ");
}

export type TurnWord = "running" | "waiting" | "ending";
export const turnWord = (t: TermTurn): TurnWord => (t.stopping ? "ending" : t.state);

/** What a job of the opened list says about itself. */
export function stateWords(t: TermTurn, nowMs: number): string {
  if (t.stopping) return "is being ended";
  return `${t.state === "running" ? "runs" : "waits"}, ${lasting(t, nowMs)}`;
}

/** Only one that waits behind another waiting one can go before it. */
export function canGoFirst(t: TermTurn, turns: readonly TermTurn[]): boolean {
  const next = turns.find((o) => o.state === "waiting" && !o.stopping);
  return t.state === "waiting" && !t.stopping && next !== undefined && next.id !== t.id;
}

export function stopQuestion(t: TermTurn): { title: string; body: string; confirmLabel: string } {
  return {
    title: `Stop ${jobName(t)}?`,
    body:
      t.state === "running"
        ? "The command is asked to end and is killed after 10 seconds. What it has done so far may be lost."
        : "It leaves the queue and does not run. The agent that started it is told so.",
    confirmLabel: "Stop",
  };
}

/** What each terminal has in the queue; a job that runs counts before one that waits. */
export function turnsByTerminal(turns: readonly TermTurn[]): ReadonlyMap<string, TermTurn["state"]> {
  const out = new Map<string, TermTurn["state"]>();
  for (const t of turns) if (t.term_id !== null && !out.has(t.term_id)) out.set(t.term_id, t.state);
  return out;
}

export function failureText(e: unknown): string {
  if (isTooOld(e)) return "Update kb-term on the host.";
  if (e instanceof TermsApiError && e.status === 404) return "This job is over.";
  return `The queue did not change: ${e instanceof Error ? e.message : String(e)}`;
}
