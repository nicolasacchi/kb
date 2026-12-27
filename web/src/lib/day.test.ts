import { describe, expect, it } from "vitest";
import type { ChangesProject, ChangesResponse, ChangesSession } from "../api/changes";
import type { UsageProjectRow } from "../api/generated/UsageProjectRow";
import {
  checkWords,
  COMMIT_NOTE,
  dayHref,
  dayMarkdown,
  dayWindow,
  headline,
  leftOut,
  localDayStart,
  longDay,
  nearDay,
  parseDay,
  sessionFacts,
  shiftDay,
  wantsLook,
  type DayStart,
} from "./day";
import { formatHistoryTime } from "./time";

const HOUR = 3600;
const at = (iso: string): number => Date.parse(iso) / 1000;

/** Midnight in a zone that is `before` hours east until `change` and `after` hours east from then on. */
const zone =
  (change: number, before: number, after: number): DayStart =>
  (y, m, d) => {
    const wall = Date.UTC(y, m - 1, d) / 1000;
    if (wall - before * HOUR < change) return wall - before * HOUR;
    // A midnight the clocks skip: the day begins at the change.
    return Math.max(wall - after * HOUR, change);
  };

describe("the day", () => {
  it("has 23 hours when the clocks go forward and 25 when they go back", () => {
    const hours = (key: string, start: DayStart): number => {
      const { since, until } = dayWindow(key, start);
      return (until - since) / HOUR;
    };
    const spring = zone(at("2026-03-29T01:00:00Z"), 1, 2);
    expect(hours("2026-03-28", spring)).toBe(24);
    expect(hours("2026-03-29", spring)).toBe(23);
    expect(hours("2026-03-30", spring)).toBe(24);
    expect(dayWindow("2026-03-29", spring).since).toBe(at("2026-03-28T23:00:00Z"));
    const autumn = zone(at("2026-10-25T01:00:00Z"), 2, 1);
    expect(hours("2026-10-25", autumn)).toBe(25);
    expect(hours("2026-10-26", autumn)).toBe(24);
    // The days before and after share no second and leave none out.
    expect(dayWindow("2026-10-25", autumn).until).toBe(dayWindow("2026-10-26", autumn).since);
    const midnight = zone(at("2026-09-06T04:00:00Z"), -4, -3);
    expect(hours("2026-09-06", midnight)).toBe(23);
  });

  it("begins at midnight of the browser's own zone, whichever that is", () => {
    const begin = new Date(localDayStart(2026, 5, 1) * 1000);
    expect([begin.getFullYear(), begin.getMonth(), begin.getDate(), begin.getHours()]).toEqual([2026, 4, 1, 0]);
  });

  it("steps over months, years and leap days by the calendar", () => {
    expect(shiftDay("2026-01-01", -1)).toBe("2025-12-31");
    expect(shiftDay("2028-02-28", 1)).toBe("2028-02-29");
    expect(shiftDay("2026-02-28", 1)).toBe("2026-03-01");
  });

  it("reads only a real day from the address", () => {
    expect(parseDay("2026-02-28")).toBe("2026-02-28");
    for (const bad of [null, "", "today", "2026-02-30", "2026-13-01", "2026-2-3", "0001-01-01", "2026-05-01T10:00"]) {
      expect(parseDay(bad), String(bad)).toBeNull();
    }
  });

  it("is named, and today has the bare address", () => {
    expect(longDay("2026-05-01", "en-US")).toBe("Friday, May 1, 2026");
    expect(nearDay("2026-05-01", "2026-05-01")).toBe("Today");
    expect(nearDay("2026-04-30", "2026-05-01")).toBe("Yesterday");
    expect(nearDay("2026-04-29", "2026-05-01")).toBeNull();
    expect(dayHref("2026-05-01", "2026-05-01")).toBe("/day");
    expect(dayHref("2026-04-30", "2026-05-01")).toBe("/day?d=2026-04-30");
  });
});

function talk(over: Partial<ChangesSession> = {}): ChangesSession {
  return {
    kb: "sessions",
    session_id: "s-1",
    display_name: "wire the route",
    harness: "claude",
    started_at: 1_000,
    ended_at: 9_000,
    started_before_since: true,
    went_on: true,
    closing: "**Done**, landed",
    commits: [{ kind: "commit", sha: "abc1234def", subject: "feat: it" }],
    commits_total: 3,
    active_secs: 600,
    checks: { passed: 0, failed: 1, unknown: 0 },
    live: "working",
    ...over,
  };
}

function project(over: Partial<ChangesProject> = {}): ChangesProject {
  return {
    project: "-w-alpha",
    label: "alpha",
    source: "derived",
    latest_unix: 9_000,
    sessions: [talk()],
    sessions_total: 3,
    sessions_truncated: true,
    commit_count: 5,
    active_secs: 7_500,
    active_is_most: true,
    checks: { passed: 2, failed: 1, unknown: 0 },
    written: {
      memories: 1,
      documents: 5,
      items: [{ kb: "memory", id: "m", title: "A fact", source_relative: "m.html", memory: true, at: 5_000 }],
    },
    waiting: {
      asks: [{ slug: "alpha", seq: 7, line: "Which?", who: "omp/ab12", at: 100 }],
      asks_total: 1,
      sessions: [{ session_id: "s-2", name: "ask me", harness: "omp" }],
    },
    slate: {
      slug: "alpha",
      head_seq: 9,
      closed: false,
      posts: [],
      posts_total: 2,
      posts_truncated: false,
      other_total: 1,
      retracted_total: 0,
      archived_in_window: false,
    },
    ...over,
  };
}

function answer(over: Partial<ChangesResponse> = {}): ChangesResponse {
  return {
    since_unix: 0,
    to_unix: 86_400,
    until_unix: 86_400,
    window_clamped: false,
    projects: [project()],
    projects_total: 1,
    projects_truncated: false,
    sessions_scan_capped: false,
    trivial_sessions_hidden: 0,
    totals: {
      projects: 1,
      conversations: 3,
      commits: 5,
      checks: { passed: 2, failed: 1, unknown: 0 },
      active_secs: 7_500,
      active_is_most: true,
      waiting: 2,
    },
    ...over,
  };
}

const tokens = { input: 0, output: 0, cache_read: 0, cache_write: 0, total: 1_200_000 };
const PLAN: UsageProjectRow = { project: "-w-alpha", label: "alpha", sessions: 3, tokens, share_pct: 34.2, cost_usd: null };

describe("the words", () => {
  it("copies the day as Markdown, with what was cut and what is missing", () => {
    const resp = answer({ degraded: [{ kb: "notes", lane: "written", error_class: "storage" }] });
    expect(dayMarkdown(resp, "2026-05-01", new Map([["-w-alpha", PLAN]]), "en-US")).toBe(
      [
        "# Friday, May 1, 2026",
        "",
        "1 project · 3 conversations · 5 commits · 2 checks passed, 1 failed · at most 2h 5m at work · 2 waiting for you",
        "",
        "## alpha",
        "",
        "3 conversations · 5 commits · 2 checks passed, 1 failed · at most 2h 5m at work · 6 written down · 1.2 M tokens, 34%",
        "",
        "Waiting for you:",
        "",
        "- ask me: needs an answer",
        "- Which? (omp/ab12, slate alpha #7)",
        "",
        "Conversations:",
        "",
        "- **wire the route** (Claude Code, began before this day, went on after this day, 10m at work, 1 check failed, still open): Done, landed",
        "  - `abc1234` feat: it",
        "  - 2 more commits",
        "- 2 more conversations, with 2 commits",
        "",
        "Written down, 1 memory, 5 documents:",
        "",
        "- A fact",
        "- 5 more",
        "",
        "3 posts on the slate.",
        "",
        COMMIT_NOTE,
        "",
        "kb could not read what was written down of notes.",
        "",
      ].join("\n"),
    );
  });

  it("keeps the name of a working copy beside the title", () => {
    const resp = answer({ projects: [project({ sessions: [talk({ worktree: "tell" }), talk({ display_name: "tidy up" })] })] });
    const copied = dayMarkdown(resp, "2026-05-01", undefined, "en-US");
    expect(copied).toContain("- **wire the route** (tell, Claude Code, ");
    expect(copied).toContain("- **tidy up** (Claude Code, ");
  });

  it("copies an empty day as one", () => {
    const none = answer({ projects: [], projects_total: 0, totals: undefined });
    expect(dayMarkdown(none, "2026-05-01", undefined, "en-US")).toBe("# Friday, May 1, 2026\n\nNothing recorded.\n");
  });

  it("says nothing with a zero", () => {
    expect(checkWords({ passed: 0, failed: 0, unknown: 0 })).toBeNull();
    expect(checkWords({ passed: 1, failed: 0, unknown: 2 })).toBe("1 check passed, 2 without a clear end");
    const quiet = { passed: 0, failed: 0, unknown: 0 };
    const totals = { projects: 1, conversations: 1, commits: 0, checks: quiet, active_secs: 0, active_is_most: false, waiting: 0 };
    expect(headline(answer({ totals }))).toBe("1 project · 1 conversation");
  });

  it("says when a conversation ran by the clock where the day holds both ends", () => {
    const clock = (t: number): string => formatHistoryTime(t, "hhmm-only");
    const inside = talk({ started_before_since: false, went_on: undefined, checks: undefined });
    expect(sessionFacts(inside)).toEqual(["Claude Code", `from ${clock(1_000)}, until ${clock(9_000)}`, "10m at work"]);
  });

  it("wants a look at what failed or waits, and at nothing else", () => {
    expect(wantsLook(project())).toBe(true);
    expect(wantsLook(project({ waiting: undefined }))).toBe(true);
    expect(wantsLook(project({ checks: undefined }))).toBe(true);
    expect(wantsLook(project({ checks: { passed: 9, failed: 0, unknown: 3 }, waiting: undefined }))).toBe(false);
  });

  it("names everything that is not on the page", () => {
    const resp = answer({
      projects_total: 4,
      sessions_scan_capped: true,
      trivial_sessions_hidden: 1,
      slates_skipped: ["beta", "gamma"],
      degraded: [{ kb: "sessions", lane: "sessions", error_class: "timeout" }],
    });
    expect(leftOut(resp)).toEqual([
      "kb could not read the conversations of sessions.",
      "kb could not read the slates beta, gamma.",
      "There are more conversations than kb reads at once. The latest are here.",
      "3 more projects not shown. The sums count them too.",
      "1 conversation without real work left out.",
    ]);
    expect(leftOut(answer())).toEqual([]);
  });
});
