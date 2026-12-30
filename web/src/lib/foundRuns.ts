import type { FoundRun } from "../api/generated/FoundRun";

// A run that worked by itself (`claude -p`, `codex exec`, `omp -p`): nobody could go on talking to it, and most of them
// are started by an agent. The daemon says so where a conversation is found; these are the words for it.

/** The line that says how many there are, and opens them. */
export const runsText = (n: number): string => (n === 1 ? "1 run that worked by itself" : `${n} runs that worked by themselves`);

/** What a row says of itself: no more than is known. */
export function runFact(found: { run?: FoundRun; started_by?: string }): string | null {
  switch (found.run) {
    case undefined:
      return null;
    case "recorded":
      return found.started_by === undefined ? "ran by itself" : "started by an agent";
    default:
      return "maybe started by an agent";
  }
}
