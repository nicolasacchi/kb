// The timer of a saved launch, in words and in the form (server side:
// crates/kb-server/src/terminal/timers.rs). The daemon keeps the time as a clock
// on a wall shows it, with the zone of the device it was set on, and says itself
// when it is due next. Pure rules only.

import type { TermLaunchRun } from "../../api/generated/TermLaunchRun";
import type { TermLaunchTimer } from "../../api/generated/TermLaunchTimer";
import { firstPromptPresent } from "../hub/firstPrompt";
import type { TermLaunch } from "./launchesApi";

export type { TermLaunchRun, TermLaunchTimer };

/** Monday is 1, as on the wire. */
export const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] as const;
export const DAY_NAMES = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"] as const;

export const pageZone = (): string => Intl.DateTimeFormat().resolvedOptions().timeZone;

export const newTimer = (): TermLaunchTimer => ({ at: "08:00", days: [1, 2, 3, 4, 5], zone: pageZone() });

export const sameTimer = (a: TermLaunchTimer | undefined, b: TermLaunchTimer | undefined): boolean =>
  a === b ||
  (a !== undefined && b !== undefined && a.at === b.at && a.zone === b.zone && a.days.join() === b.days.join());

export const withDay = (days: readonly number[], day: number, on: boolean): number[] =>
  [...days.filter((d) => d !== day), ...(on ? [day] : [])].sort((a, b) => a - b);

/** Why this launch cannot start by itself, or null. The daemon refuses the same. */
export function timerIssue(harness: string, prompt: string): string | null {
  if (harness !== "claude" && harness !== "omp") return "Only Claude and omp can start at a set time.";
  if (!firstPromptPresent(prompt)) return "To start at a set time it needs a first prompt: nobody is there to type one.";
  return null;
}

/** What is missing in a timer that is on, or null. */
export function timerGap(t: TermLaunchTimer): string | null {
  if (!/^\d\d:\d\d$/.test(t.at)) return "Enter a time.";
  return t.days.length === 0 ? "Choose at least one day." : null;
}

function daysWords(days: readonly number[]): string {
  if (days.length === 7) return "every day";
  const inARow = days.length > 2 && days.every((d, i) => i === 0 || d === (days[i - 1] ?? 0) + 1);
  const name = (d: number | undefined): string => DAYS[(d ?? 1) - 1] ?? "";
  return inARow ? `${name(days[0])} to ${name(days[days.length - 1])}` : days.map(name).join(", ");
}

/** "Mon to Fri at 08:00", with the zone when it is not the one of this page. */
export function timerWords(t: TermLaunchTimer, here: string = pageZone()): string {
  return `${daysWords(t.days)} at ${t.at}${t.zone === here ? "" : ` (${t.zone})`}`;
}

/** "today at 08:00", in the time of this page. */
export function whenWords(unix: number, nowMs: number): string {
  const at = new Date(unix * 1000);
  const clock = at.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
  const away = (days: number): boolean => {
    const day = new Date(nowMs);
    day.setDate(day.getDate() + days);
    return day.toDateString() === at.toDateString();
  };
  if (away(0)) return `today at ${clock}`;
  if (away(1)) return `tomorrow at ${clock}`;
  if (away(-1)) return `yesterday at ${clock}`;
  return `${at.toLocaleDateString("en-GB", { weekday: "short", day: "numeric", month: "short" })} at ${clock}`;
}

/** The daemon's reason as a sentence: the ones of the launch route begin small and end open. */
const sentence = (why: string | undefined): string =>
  why === undefined || why === "" ? "" : ` ${why[0]?.toUpperCase()}${why.slice(1)}${/[.!?]$/.test(why) ? "" : "."}`;

/** What came of the last time it was due, and why it is not as wanted. It can follow the name of the launch. */
export function runWords(run: TermLaunchRun, nowMs: number, afterName = false): string {
  const when = whenWords(run.due_unix, nowMs);
  switch (run.outcome) {
    case "starting":
      return "Starting now.";
    case "sent":
      return `Started ${when}.`;
    case "unsent":
      return `${afterName ? "started" : "Started"} ${when}.${sentence(run.why)}`;
    default:
      return `${afterName ? "did" : "Did"} not start ${when}.${sentence(run.why)}`;
  }
}

export const wentWrong = (run: TermLaunchRun): boolean => run.outcome !== "starting" && run.outcome !== "sent";

/** The terminal the message about a run leads to. A run that was missed or cut off only carries the one of the time before. */
export const runTerm = (run: TermLaunchRun): string | undefined =>
  run.outcome === "missed" || run.outcome === "interrupted" ? undefined : run.term;

/** The saved launches whose last run went wrong, as long as nobody has read it. */
export const unreadRuns = (items: readonly TermLaunch[]): (TermLaunch & { last: TermLaunchRun })[] =>
  items.filter((l): l is TermLaunch & { last: TermLaunchRun } => l.last !== undefined && wentWrong(l.last) && l.last.seen !== true);
