// RUNS - what a run is called on the page, and the text its result goes to the agent as. Pure.

import type { TermRun } from "../../api/generated/TermRun";
import type { TermRunText } from "../../api/generated/TermRunText";

export type RunTone = "run" | "wait" | "ok" | "bad";

export const RUN_PASSWORD_TEXT = "Waiting for your password";

/** The command that failed, from 1; null when none did or the state does not say. */
export function failedStep(run: TermRun): number | null {
  const at = run.steps.map((s) => s.state).lastIndexOf("failed");
  return at === -1 ? null : at + 1;
}

/** `(exit code 2)`, or nothing when the run does not know. */
function howEnded(run: TermRun, n: number): string {
  const s = run.steps[n - 1];
  if (s === undefined) return "";
  if (s.signal !== null) return ` (signal ${s.signal})`;
  return s.code === null ? "" : ` (exit code ${s.code})`;
}

export function runStatus(run: TermRun): { text: string; tone: RunTone } {
  switch (run.state) {
    case "done":
      // A command that was passed over stays failed.
      return failedStep(run) === null ? { text: "Done", tone: "ok" } : { text: "Done, without the command that failed", tone: "ok" };
    case "failed": {
      const n = failedStep(run) ?? 1;
      return { text: `${run.steps.length > 1 ? `Failed: it stopped at command ${n}` : "Failed"}${howEnded(run, n)}`, tone: "bad" };
    }
    case "stopped":
      return { text: run.still_running ? "Stopped, but a program of another user is still running" : "Stopped", tone: "bad" };
    case "lost":
      return { text: "Its terminal ended, and the output with it", tone: "bad" };
    default:
      // A state of a newer runner reads as this one too.
      return run.password ? { text: RUN_PASSWORD_TEXT, tone: "wait" } : { text: "Running", tone: "run" };
  }
}

/** The state is one this page knows as over. */
export const isOver = (run: TermRun): boolean => run.state === "done" || run.state === "failed" || run.state === "stopped" || run.state === "lost";

/** The mark before a command and its word, or null: its number stands there. */
export function stepMark(run: TermRun, i: number): { sign: string; word: string; tone: RunTone | "off" } | null {
  switch (run.steps[i]?.state) {
    case "done":
      return { sign: "\u2713", word: "done", tone: "ok" };
    case "failed":
      return { sign: "\u2715", word: "failed", tone: "bad" };
    case "stopped":
      return { sign: "\u2715", word: "stopped", tone: "bad" };
    case "running":
      return { sign: "\u25b8", word: "running", tone: "run" };
    default:
      return isOver(run) ? { sign: "\u2013", word: "not run", tone: "off" } : null;
  }
}

/** The text for the agent: how it ended, then the last `lines` lines of what the terminal showed. */
export function resultText(run: TermRun, out: TermRunText, lines: number): string {
  const all = out.text.replace(/\s+$/, "").split("\n");
  const kept = all.slice(-Math.max(1, lines));
  const text = kept.join("\n");
  const cut = out.cut || kept.length < all.length;
  const status = runStatus(run).text;
  const head = `I ran ${run.steps.length > 1 ? "these commands" : "this"}. ${status}.${text === "" ? " It printed nothing." : cut ? " This is the end of the output:" : ""}`;
  return text === "" ? head : `${head}\n${text}`;
}
