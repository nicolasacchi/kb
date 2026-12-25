import { describe, expect, it } from "vitest";
import type { TermLaunch } from "./launchesApi";
import { runWords, timerGap, timerIssue, timerWords, unreadRuns, whenWords, withDay, type TermLaunchRun } from "./timer";

const at = (day: number, hour: number, minute = 0): number => new Date(2026, 11, day, hour, minute).getTime();
const timer = (days: number[], zone = "Europe/Rome") => ({ at: "08:00", days, zone });

describe("a timer in words", () => {
  it("names days in a row as a span, others one by one, and a zone that is not the one of the page", () => {
    const words = (days: number[]) => timerWords(timer(days), "Europe/Rome");
    expect(words([1, 2, 3, 4, 5, 6, 7])).toBe("every day at 08:00");
    expect(words([1, 2, 3, 4, 5])).toBe("Mon to Fri at 08:00");
    expect(words([6, 7])).toBe("Sat, Sun at 08:00");
    expect(words([1, 3, 5])).toBe("Mon, Wed, Fri at 08:00");
    expect(timerWords(timer([1]), "Asia/Tokyo")).toBe("Mon at 08:00 (Europe/Rome)");
  });

  it("says today, tomorrow and yesterday by the calendar, not by hours", () => {
    const now = at(25, 23, 50);
    expect(whenWords(at(26, 0, 5) / 1000, now)).toBe("tomorrow at 00:05");
    expect(whenWords(at(25, 8) / 1000, now)).toBe("today at 08:00");
    expect(whenWords(at(24, 8) / 1000, now)).toBe("yesterday at 08:00");
    expect(whenWords(at(28, 8) / 1000, now)).toBe("Mon 28 Dec at 08:00");
  });

  it("what came of a run carries the reason of the daemon", () => {
    const run = (outcome: TermLaunchRun["outcome"], why?: string): TermLaunchRun => ({ due_unix: at(25, 8) / 1000, outcome, why });
    const now = at(25, 9);
    expect(runWords(run("sent"), now)).toBe("Started today at 08:00.");
    expect(runWords(run("unsent", "The agent asks something first."), now)).toBe(
      "Started today at 08:00. The agent asks something first.",
    );
    expect(runWords(run("refused", "terminal limit reached: 8 of 8 live terminals; end one first"), now)).toBe(
      "Did not start today at 08:00. Terminal limit reached: 8 of 8 live terminals; end one first.",
    );
    expect(runWords(run("skipped"), now, true)).toBe("did not start today at 08:00.");
  });
});

describe("a timer in the form", () => {
  it("needs an agent that tells when it is ready, a prompt, a time and a day", () => {
    expect(timerIssue("codex", "go")).toContain("Only Claude and omp");
    expect(timerIssue("claude", "  ")).toContain("first prompt");
    expect(timerIssue("omp", "go")).toBeNull();
    expect(timerGap(timer([]))).toBe("Choose at least one day.");
    expect(timerGap({ ...timer([1]), at: "" })).toBe("Enter a time.");
    expect(timerGap(timer([1]))).toBeNull();
    expect(withDay([1, 5], 3, true)).toEqual([1, 3, 5]);
    expect(withDay([1, 3, 5], 3, false)).toEqual([1, 5]);
  });
});

it("a run is news only when it went wrong and nobody has read it", () => {
  const item = (id: string, last?: TermLaunchRun): TermLaunch => ({ id, name: id, harness: "claude", cwd: "/srv", last });
  const items = [
    item("never"),
    item("good", { due_unix: 1, outcome: "sent" }),
    item("now", { due_unix: 1, outcome: "starting" }),
    item("bad", { due_unix: 1, outcome: "refused" }),
    item("read", { due_unix: 1, outcome: "missed", seen: true }),
  ];
  expect(unreadRuns(items).map((l) => l.id)).toEqual(["bad"]);
});
