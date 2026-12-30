import { describe, expect, it } from "vitest";
import type { ChangesProject, ChangesResponse, ChangesSession } from "../api/changes";
import type { UsageProjectRow } from "../api/generated/UsageProjectRow";
import {
  checkWords,
  commitLines,
  commitNote,
  cutShort,
  dayMarkdown,
  dayWindow,
  firstDay,
  groupSums,
  headline,
  localDayStart,
  longDay,
  moreConversations,
  onlyProject,
  parseDay,
  rowFacts,
  sessionFacts,
  shiftDay,
  shortWords,
  todayKey,
  unread,
  whatWasDone,
  type DayStart,
} from "./day";
import { mkWay, ORIGIN_WORDS } from "./sessionWays.testutil";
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
      const { since, until } = dayWindow(key, 1, start);
      return (until - since) / HOUR;
    };
    const spring = zone(at("2026-03-29T01:00:00Z"), 1, 2);
    expect(hours("2026-03-28", spring)).toBe(24);
    expect(hours("2026-03-29", spring)).toBe(23);
    expect(hours("2026-03-30", spring)).toBe(24);
    expect(dayWindow("2026-03-29", 1, spring).since).toBe(at("2026-03-28T23:00:00Z"));
    const autumn = zone(at("2026-10-25T01:00:00Z"), 2, 1);
    expect(hours("2026-10-25", autumn)).toBe(25);
    expect(hours("2026-10-26", autumn)).toBe(24);
    // The days before and after share no second and leave none out.
    expect(dayWindow("2026-10-25", 1, autumn).until).toBe(dayWindow("2026-10-26", 1, autumn).since);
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

  it("is named", () => {
    expect(longDay("2026-05-01", "en-US")).toBe("Friday, May 1, 2026");
  });
});

describe("the seven days", () => {
  it("are seven days of the calendar over a change of the clocks, not seven times 24 hours", () => {
    const hours = (last: string, start: DayStart): number => {
      const { since, until } = dayWindow(last, 7, start);
      return (until - since) / HOUR;
    };
    const spring = zone(at("2026-03-29T01:00:00Z"), 1, 2);
    expect(hours("2026-03-28", spring)).toBe(7 * 24);
    expect(hours("2026-03-29", spring)).toBe(7 * 24 - 1);
    expect(hours("2026-04-04", spring)).toBe(7 * 24 - 1);
    expect(hours("2026-04-05", spring)).toBe(7 * 24);
    const autumn = zone(at("2026-10-25T01:00:00Z"), 2, 1);
    expect(hours("2026-10-31", autumn)).toBe(7 * 24 + 1);
    // Seven days, and the seven before: no second twice, none left out.
    expect(dayWindow("2026-10-31", 7, autumn).since).toBe(dayWindow("2026-10-24", 7, autumn).until);
    expect(dayWindow("2026-10-31", 7, autumn).since).toBe(dayWindow("2026-10-25", 1, autumn).since);
  });

  it("move on at midnight", () => {
    const before = todayKey(new Date(2026, 11, 30, 23, 59, 59).getTime());
    const after = todayKey(new Date(2026, 11, 31, 0, 0, 0).getTime());
    expect([before, after]).toEqual(["2026-12-30", "2026-12-31"]);
    expect([firstDay(before, 7), firstDay(after, 7)]).toEqual(["2026-12-24", "2026-12-25"]);
    expect(firstDay("2026-05-01", 1)).toBe("2026-05-01");
  });

  it("are said in one line, with the year only where it is another one", () => {
    expect(whatWasDone("2026-12-30", 7, "2026-12-30")).toBe("What was done, Dec 24 to Dec 30");
    expect(whatWasDone("2026-01-02", 7, "2026-12-30")).toBe("What was done, Dec 27, 2025 to Jan 2, 2026");
    expect(whatWasDone("2026-12-30", 1, "2026-12-30")).toBe("What was done today");
    expect(whatWasDone("2026-12-29", 1, "2026-12-30")).toBe("What was done on Tuesday, December 29");
    expect(whatWasDone("2025-12-29", 1, "2026-12-30")).toBe("What was done on Monday, December 29, 2025");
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
    expect(dayMarkdown(resp, "2026-05-01", 1, new Map([["-w-alpha", PLAN]]), "en-US")).toBe(
      [
        "# Friday, May 1, 2026",
        "",
        "1 project · 3 conversations · 5 commits · 2 checks passed, 1 failed · at most 2h 5m at work",
        "",
        "## alpha",
        "",
        "3 conversations · 5 commits · 2 checks passed, 1 failed · at most 2h 5m at work · 6 written down · 1.2 M tokens, 34%",
        "",
        "Conversations:",
        "",
        "- **wire the route** (Claude Code, began before this day, went on after this day, 10m at work, 1 check failed, still open): Done, landed",
        "  - `abc1234` feat: it",
        "  - 2 more commits",
        "- 2 more conversations",
        "",
        "Written down, 1 memory, 5 documents:",
        "",
        "- A fact",
        "- 5 more",
        "",
        commitNote(1),
        "",
        "kb could not read what was written down of notes.",
        "",
      ].join("\n"),
    );
  });

  it("keeps the name of a working copy beside the title", () => {
    const resp = answer({ projects: [project({ sessions: [talk({ worktree: "tell" }), talk({ display_name: "tidy up" })] })] });
    const copied = dayMarkdown(resp, "2026-05-01", 1, undefined, "en-US");
    expect(copied).toContain("- **wire the route** (tell, Claude Code, ");
    expect(copied).toContain("- **tidy up** (Claude Code, ");
  });

  it("copies the ways of one conversation as one, and says which came from which", () => {
    const family = { family: "s-first", way_count: 2 };
    const sessions = [talk({ ...family, session_id: "s-2", origin: mkWay() }), talk({ ...family, session_id: "s-first" })];
    const copied = dayMarkdown(answer({ projects: [project({ sessions })] }), "2026-05-01", 1, undefined, "en-US");
    expect(copied).toContain("1 project · 2 conversations · ");
    expect(copied).toContain("\n2 conversations · 5 commits");
    expect(copied.split(ORIGIN_WORDS)).toHaveLength(2);
  });

  it("copies an empty day as one", () => {
    const none = answer({ projects: [], projects_total: 0, totals: undefined });
    expect(dayMarkdown(none, "2026-05-01", 1, undefined, "en-US")).toBe("# Friday, May 1, 2026\n\nNothing recorded.\n");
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

  it("says of a row when it ended, with what, and only what there is", () => {
    const noon = new Date(2026, 4, 1, 12, 5).getTime() / 1000;
    const row = talk({ ended_at: noon, went_on: undefined, checks: { passed: 4, failed: 0, unknown: 2 } });
    // What passed, what has no clear end and the hours are in the copied text only.
    expect(rowFacts(row, "2026-05-01", "en-US")).toEqual(["today 12:05", "Claude Code", "3 commits"]);
    expect(rowFacts({ ...row, harness: "omp", commits_total: 0, checks: { passed: 0, failed: 1, unknown: 0 } }, "2026-05-02", "en-US")).toEqual([
      "Friday 12:05",
      "omp",
      "1 check failed",
    ]);
    // Its end is after the days shown, so no hour of it is said.
    expect(rowFacts(talk({ checks: undefined }), "2026-05-01", "en-US")[0]).toBe("went on later");
  });

  it("sums up a project with every commit, and its short runs with their share", () => {
    const short = { total: 14, commits: 1, sessions: [talk({ session_id: "s-9" })] };
    const p = project({ sessions_total: 17, talks_total: 3, short_runs: short });
    expect(groupSums(p)).toBe("3 conversations, 5 commits, 5 documents");
    expect(shortWords(short)).toBe("14 short runs, 1 commit");
    expect(shortWords({ ...short, total: 1, commits: 0 })).toBe("1 short run");
    // The ways of one conversation are one.
    const [one] = p.sessions;
    expect(groupSums(project({ talks_total: 2, commit_count: 0, written: undefined, sessions: [{ ...one, family: "f" }, { ...one, family: "f" }] }))).toBe("1 conversation");
    expect(moreConversations(p)).toBe("2 more conversations");
    expect(moreConversations(project({ talks_total: 1 }))).toBeNull();
    // A daemon that does not fold short runs says none.
    expect(groupSums(project({ written: undefined, commit_count: 0 }))).toBe("3 conversations");
  });

  it("lists the commits it was given and counts those it was not", () => {
    const got = commitLines(project());
    expect(got.lines.map((c) => [c.sha, c.subject, c.session.session_id])).toEqual([["abc1234def", "feat: it", "s-1"]]);
    expect([got.more, got.short]).toEqual([4, 0]);
    // Those of the short runs are not lost: the page says where they are.
    const apart = commitLines(project({ short_runs: { total: 2, commits: 3, sessions: [] } }));
    expect([apart.more, apart.short]).toEqual([1, 3]);
  });

  it("copies seven days with the hours, what has no clear end, and the short runs apart", () => {
    const run = talk({ session_id: "s-9", display_name: "tidy up", closing: undefined, commits: [], commits_total: 0, live: undefined });
    const p = project({
      talks_total: 1,
      written: undefined,
      sessions: [talk({ checks: { passed: 1, failed: 0, unknown: 2 }, commits_total: 1, live: undefined })],
      short_runs: { total: 3, commits: 0, sessions: [run] },
    });
    const copied = dayMarkdown(answer({ projects: [p] }), "2026-12-30", 7, undefined, "en-US");
    expect(copied.startsWith("# Thursday, December 24, 2026 to Wednesday, December 30, 2026\n")).toBe(true);
    expect(copied).toContain("began before these days, went on after these days, 10m at work, 1 check passed, 2 without a clear end");
    expect(copied).toContain("3 short runs:\n\n- **tidy up** (");
    expect(copied).toContain("\n- 2 more short runs\n");
    expect(copied).toContain(commitNote(7));
  });

  it("takes one project out by its id or its name, without the sums of all", () => {
    const resp = answer({ projects: [project(), project({ project: "-w-beta", label: "beta" })], projects_total: 5 });
    for (const name of ["-w-beta", "beta"]) {
      const only = onlyProject(resp, name);
      expect(only?.projects.map((p) => p.label)).toEqual(["beta"]);
      expect(only?.totals).toBeUndefined();
      expect(cutShort(only ?? resp)).toEqual([]);
    }
    expect(onlyProject(resp, "gamma")).toBeNull();
  });

  it("names what could not be read, and what is not on the page", () => {
    const resp = answer({
      projects_total: 4,
      sessions_scan_capped: true,
      trivial_sessions_hidden: 1,
      degraded: [{ kb: "sessions", lane: "sessions", error_class: "timeout" }],
    });
    expect(unread(resp)).toEqual(["kb could not read the conversations of sessions."]);
    expect(cutShort(resp)).toEqual([
      "There are more conversations than kb reads at once. The latest are here.",
      "3 more projects not shown.",
      "1 conversation without real work left out.",
    ]);
    expect([...unread(answer()), ...cutShort(answer())]).toEqual([]);
  });
});
