import { afterEach, describe, expect, it } from "vitest";
import { NO_GROUP } from "../groups/groupPlace";
import type { TermRow } from "../../api/terms";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { LiveState } from "../../api/generated/LiveState";
import { openTermParam } from "../../lib/termId";
import { endedOf } from "../pause/pauseTestKit";
import type { AutoNameEntry } from "./autoName";
import {
  HUB_PATH,
  UNPLACED_PROJECT,
  buildHubUrl,
  coerceTermFacts,
  filterHub,
  hubFilterOptions,
  joinHub,
  needsYouIds,
  orderHub,
  parseHubUrl,
  termHarness,
  type HubFilter,
  type HubPrefs,
  type HubRow,
  type HubUrl,
} from "./termHub";
import { scopeRows } from "./scope";
import { keepScope, resetScopeForTest, type Scope } from "./scopeHere";

function term(id: string, o: Partial<TermRow> = {}): TermRow {
  return {
    id,
    harness: "claude",
    cwd: `/work/${id}`,
    started_unix: 1000,
    resume_sid: null,
    pane_pid: 1,
    cols: 80,
    rows: 24,
    bracket_paste_flag: false,
    pane_dead: false,
    exit_code: null,
    grid_owner: null,
    conf_version: 1,
    anchor_pid: null,
    stale: false,
    session_id: `s-${id}`,
    state: null,
    blocked: false,
    ...o,
  };
}

function live(sid: string, o: Partial<LiveStatusRow> = {}): LiveStatusRow {
  return {
    session_id: sid,
    harness: "claude",
    holder: "agent",
    state: "waiting",
    source: "hook",
    confidence: "exact",
    since_unix: 500,
    since_secs: 10,
    resume: "r",
    blocked: false,
    ...o,
  } as LiveStatusRow;
}

const NOPREFS: HubPrefs = { labels: {}, pins: new Set() };
const named = (names: Record<string, AutoNameEntry>): HubPrefs => ({ labels: {}, pins: new Set(), names });
const prefs = (labels: Record<string, string>, pins: string[]): HubPrefs => ({
  labels,
  pins: new Set(pins),
});

describe("joinHub", () => {
  it("joins bound terms, keeps unbound, drops orphan live rows", () => {
    const rows = joinHub(
      [term("a"), term("b", { session_id: null }), term("c", { session_id: undefined })],
      [live("s-a", { title: "Fix it" }), live("s-zzz")],
      NOPREFS,
    );
    expect(rows.map((r) => r.term.id)).toEqual(["a", "b", "c"]);
    expect(rows[0].live?.session_id).toBe("s-a");
    expect(rows[0].title).toBe("Fix it");
    expect(rows[1].live).toBeNull();
    expect(rows[1].title).toBe("starting…");
    expect(rows[2].live).toBeNull();
  });

  it("falls back to the project, harness and start time when bound but no live row", () => {
    const [r] = joinHub([term("a", { cwd: "/srv/app/" })], [], NOPREFS);
    expect(r.title).toBe("app, claude, 00:16");
    expect(r.project).toBe("app");
  });

  it("one that ended keeps the name of the session it can be resumed with, and is bound to none", () => {
    const resume = { available: true, unavailable: null, harness: "omp", cwd: "/w", renderer: null, resume_sid: "s-old" };
    const [r] = joinHub(
      [term("a", { session_id: null, stale: true, ended: endedOf({ reason: "host_restart", resume }) })],
      [live("s-old", { title: "Fix it" })],
      NOPREFS,
    );
    expect(r.title).toBe("Fix it");
    expect(r.live).toBeNull();
    expect(r.run).toBe("ended");
  });

  it("project is '/' for the root or an empty cwd", () => {
    const rows = joinHub([term("a", { cwd: "/" }), term("b", { cwd: "" })], [], NOPREFS);
    expect(rows.map((r) => r.project)).toEqual(["/", "/"]);
  });

  it("first live match wins on a duplicate session id", () => {
    const [r] = joinHub([term("a")], [live("s-a", { title: "one" }), live("s-a", { title: "two" })], NOPREFS);
    expect(r.live?.title).toBe("one");
  });

  it("label wins the title; pin flag is carried", () => {
    const [r] = joinHub([term("a")], [live("s-a", { title: "t" })], prefs({ a: "mine" }, ["a"]));
    expect(r.title).toBe("mine");
    expect(r.label).toBe("mine");
    expect(r.pinned).toBe(true);
  });

  it("the server's label, pin and title win over this browser's; a local copy speaks where the server has none", () => {
    const local: HubPrefs = {
      ...prefs({ a: "local", c: "local", f: "local" }, ["c", "f"]),
      names: { d: { name: "", source: "osc", osc: "Seen here", at: 1 }, e: { name: "", source: "osc", osc: "Seen here", at: 1 } },
    };
    const rows = joinHub(
      [
        term("a", { label: "server", pinned: false }),
        term("b", { label: null, pinned: false, title: "Fix login" }),
        term("c"),
        term("d", { label: null, pinned: true, title: "Fix login" }),
        term("e", { label: null, pinned: false, title: null }),
        term("f", { label: null, pinned: false, title: "Fix login" }),
      ],
      [live("s-e", { title: "First prompt" })],
      local,
    );
    expect(rows.map((r) => [r.title, r.titleSource, r.pinned])).toEqual([
      ["server", "label", false],
      ["Fix login", "osc", false],
      ["local", "label", true],
      ["Fix login", "osc", true],
      ["First prompt", "derived", false],
      ["local", "label", true],
    ]);
  });

  it("a stale row with the wire's null facts joins without throwing (filed under 'Not answering', titled by its id)", () => {
    // The runner's stale shape: every fact null (wire.rs SessionInfo stale golden).
    // One such row once threw in cwd.split("/") on every page via the app-wide notifier.
    const raw = term("s", {
      harness: null,
      cwd: null,
      started_unix: null,
      pane_pid: null,
      cols: null,
      rows: null,
      stale: true,
      session_id: null,
    });
    const [r] = joinHub([raw], [], NOPREFS);
    // Nothing is known of it, so it is not a root-directory project and not "starting".
    expect(r.project).toBe("Not answering");
    expect(r.title).toBe("s");
    expect(r.run).toBe("ended");
    expect(termHarness(raw)).toBe("unknown");
    expect(needsYouIds(joinHub([raw], [], NOPREFS))).toEqual([]);
  });
});

/** Byte for byte what the daemon lists for a terminal whose holder does not answer: every runner fact null. */
function staleWire(id: string): TermRow {
  return JSON.parse(
    `{"id":"${id}","harness":null,"cwd":null,"started_unix":null,"resume_sid":null,"pane_pid":null,"cols":null,"rows":null,"bracket_paste_flag":false,"pane_dead":false,"exit_code":null,"grid_owner":null,"conf_version":0,"anchor_pid":null,"stale":true}`,
  ) as TermRow;
}

describe("joinHub with the daemon's stale row (every fact null)", () => {
  it("does not throw, and yields a whole ended row under its own heading", () => {
    const [r] = joinHub([staleWire("deadbeef")], [], NOPREFS);
    expect(r).toMatchObject({
      tier: "ended",
      run: "ended",
      project: UNPLACED_PROJECT,
      title: "deadbeef", // its id: the heading and the headline already say "Not answering"
      titleSource: "fallback",
      needsSince: null,
      ...NO_GROUP,
    });
    expect(r.project).not.toBe("/");
    expect(r.activity).toMatchObject({
      headline: "Nothing else is known about this terminal",
      source: "state",
      exitCode: null,
      since: null,
    });
    expect(r.term).toMatchObject({ id: "deadbeef", harness: "", cwd: "", started_unix: 0, pane_pid: 0, cols: 0, rows: 0 });
  });

  it("no row says the same thing twice: heading, title and line all differ", () => {
    const names = named({ kept: { name: "Fix login", source: "derived", at: 1 } });
    const rows = joinHub(
      [staleWire("nv1"), staleWire("kept"), term("known", { stale: true, cwd: "/w/folio" })],
      [],
      names,
    );
    expect(rows.map((r) => [r.project, r.title, r.activity.headline])).toEqual([
      ["Not answering", "nv1", "Nothing else is known about this terminal"],
      // True with a remembered name too: the name is known, nothing else.
      ["Not answering", "Fix login", "Nothing else is known about this terminal"],
      // A terminal whose project is known says it is not answering in its line, once.
      ["folio", "folio, claude, 00:16", "Not answering"],
    ]);
    for (const r of rows) {
      const said = [r.project, r.title, r.activity.headline].filter((s) => /not answering/i.test(s));
      expect(said.length).toBe(1);
    }
  });

  it("the whole pipeline takes it: order, filters, chips, needs-you", () => {
    const rows = joinHub([staleWire("gone"), term("a", { blocked: true }), term("b", { pane_dead: true })], [], NOPREFS);
    const { rows: ordered, endedStart } = orderHub(rows);
    // No start time is known, so it is the oldest of the ended rows.
    expect(ordered.map((r) => r.term.id)).toEqual(["a", "b", "gone"]);
    expect(endedStart).toBe(1);
    expect(needsYouIds(rows)).toEqual(["a"]);
    expect(hubFilterOptions(rows)).toEqual({ projects: ["Not answering", "a", "b"], harnesses: ["claude"] });
    const only = scopeRows(rows, { project: UNPLACED_PROJECT });
    expect(only.map((r) => r.term.id)).toEqual(["gone"]);
    // The heading is a choice the URL can carry.
    expect(parseHubUrl("/terminals", buildHubUrl({ scope: { project: UNPLACED_PROJECT } }).split("?")[1]).scope).toEqual({ project: UNPLACED_PROJECT });
  });

  it("still shows the name this browser remembers for it", () => {
    const [r] = joinHub([staleWire("gone")], [], named({ gone: { name: "Fix login", source: "derived", sid: "s-x", at: 1 } }));
    expect([r.title, r.titleSource, r.project]).toEqual(["Fix login", "memory", UNPLACED_PROJECT]);
  });

  it("only a terminal that does not answer gets the heading: a live row with an empty cwd is still '/'", () => {
    const rows = joinHub([term("a", { cwd: "" }), term("b", { cwd: "", stale: true }), term("c", { cwd: "/", stale: true })], [], NOPREFS);
    expect(rows.map((r) => r.project)).toEqual(["/", UNPLACED_PROJECT, "/"]);
  });

  it("coerceTermFacts fills only what is missing and returns a whole row as it is", () => {
    const whole = term("a");
    expect(coerceTermFacts(whole)).toBe(whole);
    const half = { ...term("a"), cols: null, started_unix: Number.NaN } as unknown as TermRow;
    expect(coerceTermFacts(half)).toMatchObject({ cwd: "/work/a", harness: "claude", cols: 0, rows: 24, started_unix: 0 });
  });
});

describe("joinHub names", () => {
  it("says which rung named each row", () => {
    const rows = joinHub(
      [term("a"), term("b"), term("c", { session_id: null }), term("d"), term("e")],
      [
        live("s-a", { title: "Fix it" }),
        live("s-b", { name: "refactor auth", name_source: "native", title: "t" }),
        live("s-d", { title: "t" }),
      ],
      { ...prefs({ d: "mine" }, []), names: { e: { name: "old name", source: "derived", at: 1 } } },
    );
    expect(rows.map((r) => [r.title, r.titleSource])).toEqual([
      ["Fix it", "derived"],
      ["refactor auth", "native"],
      ["starting…", "fallback"],
      ["mine", "label"],
      ["old name", "memory"],
    ]);
  });

  it("an ended row with no bound session shows its remembered name", () => {
    const t = term("a", { pane_dead: true, session_id: null });
    const [kept] = joinHub([t], [], named({ a: { name: "Fix it", source: "derived", at: 1 } }));
    expect(kept.title).toBe("Fix it");
    expect(kept.titleSource).toBe("memory");
    // With nothing remembered an ended row is named by its own facts, never "starting…".
    const [bare] = joinHub([t], [], NOPREFS);
    expect(bare.title).toBe("a, claude, 00:16");
    expect(bare.titleSource).toBe("fallback");
  });

  it("two nameless terminals of one project are told apart, and neither name changes when the other appears or goes", () => {
    const ended = { cwd: "/w/kb", pane_dead: true, session_id: null };
    const first = term("a", { ...ended, started_unix: 1000 });
    const second = term("b", { ...ended, started_unix: 5000 });
    const titles = (terms: TermRow[]) => joinHub(terms, [], NOPREFS).map((r) => r.title);
    const [a, b] = titles([first, second]);
    expect(a).not.toBe(b);
    expect(titles([first])).toEqual([a]);
    expect(titles([second])).toEqual([b]);
    // The same for two that still run, bound to sessions nobody has named.
    const running = titles([term("c", { cwd: "/w/kb" }), term("d", { cwd: "/w/kb", started_unix: 5000 })]);
    expect(new Set(running).size).toBe(2);
  });

  it("the program's own terminal title outranks the derived live title, minus its spinner", () => {
    const names = named({ a: { name: "", source: "osc", osc: "\u2733 Wire the rail", at: 1 } });
    const [r] = joinHub([term("a")], [live("s-a", { title: "kb title" })], names);
    expect(r.title).toBe("Wire the rail");
    expect(r.titleSource).toBe("osc");
  });

  it("a program title stamped with a session names the terminal only while that session is bound", () => {
    const names = named({
      a: { name: "Wire the rail", source: "osc", osc: "Wire the rail", oscSid: "s-a", at: 1 },
      b: { name: "Old task", source: "osc", osc: "Old task", oscSid: "s-before", at: 1 },
      c: { name: "Old task", source: "osc", osc: "Old task", oscSid: "s-c", at: 1 },
    });
    const rows = joinHub(
      [term("a"), term("b"), term("c", { session_id: null, pane_dead: true })],
      [live("s-a", { title: "kb title" }), live("s-b", { title: "New task" })],
      names,
    );
    expect(rows.map((r) => [r.title, r.titleSource])).toEqual([
      ["Wire the rail", "osc"],
      ["New task", "derived"], // the terminal now runs another session: its name wins
      ["Old task", "memory"], // ended and unbound: the name it last had
    ]);
  });

  it("a remembered name is shown for its own session or a row with none, never for another session", () => {
    const entry = (sid: string): AutoNameEntry => ({ name: "Old task", source: "derived", sid, at: 1 });
    const rows = joinHub(
      [
        term("same"),
        term("rebound"),
        term("unbound", { session_id: null }),
        term("ended", { session_id: null, pane_dead: true }),
      ],
      [],
      named({ same: entry("s-same"), rebound: entry("s-before"), unbound: entry("s-x"), ended: entry("s-y") }),
    );
    expect(rows.map((r) => [r.term.id, r.title, r.titleSource])).toEqual([
      ["same", "Old task", "memory"],
      ["rebound", "rebound, claude, 00:16", "fallback"], // its own facts, not the old session's task
      ["unbound", "Old task", "memory"],
      ["ended", "Old task", "memory"],
    ]);
  });

  it("a live title that only echoes the harness or the folder is not a name", () => {
    const rows = joinHub(
      [term("a"), term("b", { cwd: "/srv/app" })],
      [live("s-a", { title: "\u2810 Claude Code" }), live("s-b", { title: "/srv/app" })],
      NOPREFS,
    );
    expect(rows.map((r) => [r.title, r.titleSource])).toEqual([
      ["a, claude, 00:16", "fallback"],
      ["app, claude, 00:16", "fallback"],
    ]);
  });

  it("names are read by own key only (an id that is an Object.prototype member)", () => {
    const [r] = joinHub([term("constructor")], [], named({}));
    expect(r.title).toBe("constructor, claude, 00:16"); // the project basename of /work/constructor
    expect(r.titleSource).toBe("fallback");
    expect(r.label).toBeNull();
  });

  it("another terminal's remembered name is never used", () => {
    const [r] = joinHub([term("a")], [], named({ b: { name: "other", source: "native", at: 1 } }));
    expect(r.titleSource).toBe("fallback");
  });
});

describe("run state", () => {
  it("a pinned working row keeps the pinned tier and still says it is working", () => {
    const [r] = joinHub([term("a")], [live("s-a", { state: "working" })], prefs({}, ["a"]));
    expect(r.tier).toBe("pinned");
    expect(r.run).toBe("working");
    expect(r.activity.run).toBe("working");
  });

  it("tells stalled from working, which the tier does not", () => {
    const rows = joinHub(
      [term("a"), term("b")],
      [live("s-a", { state: "working" }), live("s-b", { state: "stalled" })],
      NOPREFS,
    );
    expect(rows.map((r) => r.tier)).toEqual(["working", "working"]);
    expect(rows.map((r) => r.run)).toEqual(["working", "stalled"]);
  });

  it("a live pane with no session is starting; a bound one with no beat yet is idle", () => {
    const rows = joinHub([term("a", { session_id: null }), term("b")], [], NOPREFS);
    expect(rows.map((r) => r.run)).toEqual(["starting", "idle"]);
    expect(rows.map((r) => r.tier)).toEqual(["idle", "idle"]);
  });

  it("an unbound pane the term row already reports on is not starting", () => {
    const [r] = joinHub([term("a", { session_id: null, state: "working" })], [], NOPREFS);
    expect(r.run).toBe("working");
  });

  it("the live row's state wins over the term row's", () => {
    const [r] = joinHub([term("a", { state: "working" })], [live("s-a", { state: "waiting" })], NOPREFS);
    expect(r.run).toBe("idle");
  });

  it("ended and needs come from the pane and either blocked flag", () => {
    const rows = joinHub(
      [
        term("a", { pane_dead: true, blocked: true, state: "working" }),
        term("b", { blocked: true }),
        term("c"),
      ],
      [live("s-c", { state: "working", blocked: true })],
      prefs({}, ["a", "b", "c"]),
    );
    expect(rows.map((r) => r.run)).toEqual(["ended", "needs", "needs"]);
  });

  it("a terminal whose holder does not answer is ended in tier and run alike, and ordered with the ended rows", () => {
    const rows = joinHub(
      [
        term("gone", { stale: true, started_unix: 300 }),
        term("gone-busy", { stale: true, state: "working", blocked: true, started_unix: 200 }),
        term("idle", { started_unix: 100 }),
        term("dead", { pane_dead: true, stale: true, exit_code: 2, started_unix: 400 }),
      ],
      [live("s-gone", { state: "working", last_tool: "Edit" })],
      NOPREFS,
    );
    const by = Object.fromEntries(rows.map((r) => [r.term.id, r]));
    expect(rows.map((r) => r.run)).toEqual(["ended", "ended", "idle", "ended"]);
    expect(by.gone.activity).toMatchObject({ headline: "Not answering", source: "state", exitCode: null, since: null });
    expect(by["gone-busy"].activity).toMatchObject({ run: "ended", headline: "Not answering", since: null });
    expect(by.dead.activity).toMatchObject({ headline: "Exited with code 2", source: "exit", exitCode: 2 });
    expect(rows.map((r) => r.tier)).toEqual(["ended", "ended", "idle", "ended"]);
    // The ended part of the order holds them, newest first, after every live row.
    const ordered = orderHub(rows);
    expect(ordered.rows.map((r) => r.term.id)).toEqual(["idle", "dead", "gone", "gone-busy"]);
    expect(ordered.endedStart).toBe(1);
    expect(ordered.rows.slice(0, ordered.endedStart).every((r) => r.run !== "ended")).toBe(true);
    expect(ordered.rows.slice(ordered.endedStart).every((r) => r.run === "ended")).toBe(true);
  });

  it("a stale terminal that was blocked is not a needs-you row: nobody can answer it", () => {
    const rows = joinHub(
      [
        term("gone-asking", { stale: true, blocked: true, started_unix: 5 }),
        term("gone-asking-live", { stale: true, started_unix: 6 }),
        term("asking", { blocked: true, started_unix: 50 }),
      ],
      [live("s-gone-asking-live", { blocked: true, blocked_since_unix: 1 })],
      prefs({}, ["gone-asking"]),
    );
    expect(needsYouIds(rows)).toEqual(["asking"]);
    expect(rows.map((r) => r.needsSince)).toEqual([null, null, 50]);
    expect(filterHub(rows, { harness: null, needs: true }).map((r) => r.term.id)).toEqual(["asking"]);
  });

  it("tier is ended exactly when run is ended, whatever else the row reports", () => {
    for (const stale of [false, true])
      for (const pane_dead of [false, true])
        for (const blocked of [false, true])
          for (const pinned of [false, true])
            for (const state of [null, "working", "stalled", "waiting"] as const) {
              const [r] = joinHub([term("a", { stale, pane_dead, blocked, state })], [], prefs({}, pinned ? ["a"] : []));
              expect(r.tier === "ended").toBe(stale || pane_dead);
              expect(r.run === "ended").toBe(r.tier === "ended");
            }
  });

  it("an unbound terminal that does not answer is not 'starting'", () => {
    const [r] = joinHub([term("a", { session_id: null, stale: true })], [], NOPREFS);
    expect(r.run).toBe("ended");
    expect([r.title, r.titleSource]).toEqual(["a, claude, 00:16", "fallback"]);
  });

  it("the activity is worded from the row's own run state and block time", () => {
    const blocked = live("s-a", {
      state: "working",
      blocked: true,
      blocked_since_unix: 42,
      request: { kind: "permission", summary: "Run cargo test" },
    });
    const [needs] = joinHub([term("a")], [blocked], NOPREFS);
    expect(needs.activity).toMatchObject({ run: "needs", headline: "Run cargo test", source: "request", since: 42 });

    const [ended] = joinHub([term("b", { pane_dead: true, exit_code: 2 })], [], NOPREFS);
    expect(ended.activity).toMatchObject({ run: "ended", headline: "Exited with code 2", exitCode: 2, since: null });

    const [busy] = joinHub([term("c")], [live("s-c", { state: "working", last_tool: "Edit" })], NOPREFS);
    expect(busy.activity).toMatchObject({ run: "working", headline: "Last tool started: Edit", tool: "Edit", since: 500 });
  });
});

describe("tier table", () => {
  const deadOpts = [false, true];
  const blockedSrc = ["none", "term", "live"] as const;
  const states: Array<LiveState | null> = [null, "working", "stalled", "waiting", "cold"];
  for (const dead of deadOpts)
    for (const b of blockedSrc)
      for (const pinned of [false, true])
        for (const st of states) {
          // The list's own word counts only for a terminal without a live row.
          const asks = b === "live" || (b === "term" && st === null);
          const expected = dead
            ? "ended"
            : asks
              ? "needs"
              : pinned
                ? "pinned"
                : st === "working" || st === "stalled"
                  ? "working"
                  : "idle";
          // The run state ignores the pin and keeps stalled apart from working.
          const expectedRun = dead
            ? "ended"
            : asks
              ? "needs"
              : st === "working" || st === "stalled"
                ? st
                : "idle";
          it(`dead=${dead} blocked=${b} pinned=${pinned} state=${st} -> ${expected} / ${expectedRun}`, () => {
            const t = term("a", { pane_dead: dead, blocked: b === "term", state: st });
            const l = live("s-a", { blocked: b === "live", state: st ?? "waiting" });
            const [r] = joinHub([t], st === null && b !== "live" ? [] : [l], prefs({}, pinned ? ["a"] : []));
            expect(r.tier).toBe(expected);
            expect(r.run).toBe(expectedRun);
            expect(r.activity.run).toBe(expectedRun);
          });
        }

  it("live-only working row (term.state null) is working", () => {
    const [r] = joinHub([term("a", { state: null })], [live("s-a", { state: "working" })], NOPREFS);
    expect(r.tier).toBe("working");
  });

  it("the live row wins over the list where they say different things, both ways", () => {
    const join = (t: Partial<TermRow>, l: Partial<LiveStatusRow>): HubRow => joinHub([term("a", t)], [live("s-a", l)], NOPREFS)[0];
    expect(join({ state: "working" }, { state: "waiting" })).toMatchObject({ tier: "idle", run: "idle" });
    expect(join({ state: "waiting" }, { state: "working" })).toMatchObject({ tier: "working", run: "working" });
    // Answered: the list still has the question.
    expect(join({ blocked: true, state: "working" }, { state: "working" })).toMatchObject({ tier: "working", run: "working", needsSince: null });
    expect(needsYouIds([join({ blocked: true }, {})])).toEqual([]);
    // Asked: the list does not have it yet.
    expect(join({ blocked: false }, { blocked: true })).toMatchObject({ tier: "needs", run: "needs" });
  });

  it("a question that kb cannot confirm says so in place of the command", () => {
    const [r] = joinHub([term("a")], [live("s-a", { blocked: true, blocked_tool: "Bash", asks_unsure: true } as Partial<LiveStatusRow>)], NOPREFS);
    expect(r.activity.headline).toBe("May still be waiting for you");
  });

  it("needsSince falls back blocked_since -> since -> started", () => {
    const t = term("a", { blocked: true, started_unix: 7 });
    expect(joinHub([t], [], NOPREFS)[0].needsSince).toBe(7);
    expect(joinHub([t], [live("s-a", { blocked: true })], NOPREFS)[0].needsSince).toBe(500);
    expect(
      joinHub([t], [live("s-a", { blocked: true, blocked_since_unix: 42 })], NOPREFS)[0].needsSince,
    ).toBe(42);
    expect(joinHub([term("b")], [], NOPREFS)[0].needsSince).toBeNull();
  });
});

function fixture(): HubRow[] {
  const terms = [
    term("n-old", { blocked: true, started_unix: 10 }),
    term("n-new", { blocked: true, started_unix: 20 }),
    term("pin-b", { started_unix: 5 }),
    term("pin-a", { started_unix: 6 }),
    term("w-old", { state: "working", started_unix: 100 }),
    term("w-new", { state: "working", started_unix: 200 }),
    term("idle", { started_unix: 300 }),
    term("dead", { pane_dead: true, started_unix: 999 }),
  ];
  const lv = [
    live("s-n-old", { blocked: true, blocked_since_unix: 50 }),
    live("s-n-new", { blocked: true, blocked_since_unix: 90 }),
  ];
  return joinHub(terms, lv, prefs({ "pin-a": "Alpha", "pin-b": "Beta", dead: "x" }, ["pin-a", "pin-b", "dead"]));
}

describe("orderHub", () => {
  const want = ["n-old", "n-new", "pin-a", "pin-b", "w-new", "w-old", "idle", "dead"];
  it("orders every tier, ended last, pin never above needs", () => {
    const { rows, endedStart } = orderHub(fixture());
    expect(rows.map((r) => r.term.id)).toEqual(want);
    expect(endedStart).toBe(7);
    expect(rows[7].pinned).toBe(true);
    expect(rows[7].tier).toBe("ended");
  });

  it("is invariant under every permutation of the input", () => {
    const base = fixture();
    const perms: HubRow[][] = [];
    const permute = (a: HubRow[], n: number): void => {
      if (n === 1) {
        perms.push([...a]);
        return;
      }
      for (let i = 0; i < n; i++) {
        permute(a, n - 1);
        const j = n % 2 === 0 ? i : 0;
        [a[j], a[n - 1]] = [a[n - 1], a[j]];
      }
    };
    permute([...base], base.length);
    expect(perms.length).toBe(40320);
    for (const p of perms) expect(orderHub(p).rows.map((r) => r.term.id)).toEqual(want);
  });

  it("orders idle and ended newest-first, unlabeled pins first", () => {
    const rows = joinHub(
      [
        term("i-old", { started_unix: 1 }),
        term("i-new", { started_unix: 2 }),
        term("e-old", { pane_dead: true, started_unix: 3 }),
        term("e-new", { pane_dead: true, started_unix: 4 }),
        term("p-lab", { started_unix: 9 }),
        term("p-none", { started_unix: 9 }),
      ],
      [],
      prefs({ "p-lab": "Zed" }, ["p-lab", "p-none"]),
    );
    const { rows: out, endedStart } = orderHub(rows);
    expect(out.map((r) => r.term.id)).toEqual(["p-none", "p-lab", "i-new", "i-old", "e-new", "e-old"]);
    expect(endedStart).toBe(4);
  });

  it("endedStart is the length when nothing is ended", () => {
    const rows = joinHub([term("a"), term("b")], [], NOPREFS);
    expect(orderHub(rows).endedStart).toBe(2);
  });

  it("ties break by id", () => {
    const rows = joinHub([term("b"), term("a")], [], NOPREFS);
    expect(orderHub(rows).rows.map((r) => r.term.id)).toEqual(["a", "b"]);
  });

  it("does not depend on since_secs or any clock", () => {
    const mk = (secs: number): string[] => {
      const rows = joinHub(
        [term("a", { state: "working" }), term("b", { state: "working" }), term("c", { blocked: true })],
        [live("s-a", { since_secs: secs }), live("s-b", { since_secs: 1e6 - secs }), live("s-c", { since_secs: secs * 3 })],
        NOPREFS,
      );
      return orderHub(rows).rows.map((r) => r.term.id);
    };
    const a = mk(1);
    expect(mk(99999)).toEqual(a);
    expect(mk(500)).toEqual(a);
  });

  it("needsYouIds is oldest block first", () => {
    expect(needsYouIds(fixture())).toEqual(["n-old", "n-new"]);
  });
});

describe("filters", () => {
  const rows = joinHub(
    [
      term("a", { cwd: "/w/one", harness: "claude", blocked: true }),
      term("b", { cwd: "/w/one", harness: "omp" }),
      term("c", { cwd: "/w/two", harness: "claude" }),
      term("d", { cwd: "/w/two", harness: "codex", blocked: true }),
    ],
    [],
    NOPREFS,
  );
  const f = (p: Partial<HubFilter>): string[] =>
    filterHub(rows, { harness: null, needs: false, ...p }).map((r) => r.term.id);
  it("filters singly and ANDed", () => {
    expect(f({})).toEqual(["a", "b", "c", "d"]);
    expect(f({ harness: "claude" })).toEqual(["a", "c"]);
    expect(f({ needs: true })).toEqual(["a", "d"]);
    expect(f({ harness: "codex", needs: true })).toEqual(["d"]);
    expect(f({ harness: "omp", needs: true })).toEqual([]);
  });
  it("puts working copies under their repository, keeps their names, and still finds one by its folder", () => {
    const copies = joinHub(
      [term("a", { cwd: "/w/kb", project: "kb" }), term("b", { cwd: "/t/tell", project: "kb" }), term("c", { cwd: "/w/two" })],
      [],
      NOPREFS,
    );
    const ids = (project: string): string[] => scopeRows(copies, { project }).map((r) => r.term.id);
    expect(hubFilterOptions(copies).projects).toEqual(["kb", "two"]);
    expect(copies[1].title).toBe("tell, claude, 00:16");
    expect(ids("kb")).toEqual(["a", "b"]);
    expect(ids("tell")).toEqual(["b"]);
    expect(ids("gone")).toEqual([]);
  });
  it("options are sorted, unique, non-empty", () => {
    expect(hubFilterOptions(rows)).toEqual({
      projects: ["one", "two"],
      harnesses: ["claude", "codex", "omp"],
    });
    expect(hubFilterOptions([])).toEqual({ projects: [], harnesses: [] });
  });
});

describe("URL builder", () => {
  it("goldens", () => {
    expect(HUB_PATH).toBe("/terminals");
    expect(buildHubUrl({})).toBe("/terminals");
    expect(buildHubUrl()).toBe("/terminals");
    expect(buildHubUrl({ id: "abc12" })).toBe("/terminals/abc12");
    expect(buildHubUrl({ id: "Bad/Id" })).toBe("/terminals");
    expect(buildHubUrl({ scope: { project: "my app" }, filter: { harness: "omp", needs: true } })).toBe(
      "/terminals?project=my+app&harness=omp&needs=1",
    );
    expect(buildHubUrl({ id: "t1", filter: { needs: true } })).toBe("/terminals/t1?needs=1");
    expect(buildHubUrl({ launch: true, resume: "sess-1.a" })).toBe("/terminals?launch=1&resume=sess-1.a");
    expect(buildHubUrl({ launch: true, resume: "sess-1", anyway: true })).toBe("/terminals?launch=1&resume=sess-1&anyway=1");
    expect(buildHubUrl({ launch: true, resume: "sess-1", anyway: false })).toBe("/terminals?launch=1&resume=sess-1");
    expect(buildHubUrl({ launch: true, anyway: true })).toBe("/terminals?launch=1");
    expect(buildHubUrl({ launch: true, past: true })).toBe("/terminals?launch=1&past=1");
    expect(buildHubUrl({ resume: "sess-1" })).toBe("/terminals");
    expect(buildHubUrl({ launch: true, from: "t1" })).toBe("/terminals?launch=1&from=t1");
    expect(buildHubUrl({ launch: true, from: null })).toBe("/terminals?launch=1");
    expect(buildHubUrl({ from: "t1" })).toBe("/terminals");
    expect(buildHubUrl({ launch: true, resume: "sess-1", from: "t1" })).toBe("/terminals?launch=1&resume=sess-1");
    expect(buildHubUrl({ launch: true, resume: "bad value" })).toBe("/terminals?launch=1");
    expect(buildHubUrl({ filter: { harness: "nope" } })).toBe("/terminals");
    expect(
      buildHubUrl({ scope: { project: "p" }, filter: { needs: true, harness: "claude" }, launch: true, resume: "x" }),
    ).toBe("/terminals?project=p&harness=claude&needs=1&launch=1&resume=x");
  });
  it("never emits a cwd", () => {
    const u = buildHubUrl({ launch: true, resume: "x", scope: { project: "/etc" }, cwd: "/etc" } as never);
    expect(u).not.toMatch(/cwd|etc/);
  });
});

describe("what the window is about, in an address", () => {
  afterEach(() => resetScopeForTest());
  const GROUP = "g_0123456789ab";

  it("goldens: the project by its name, the group by its id, before every other word", () => {
    expect(buildHubUrl({ scope: { project: "my app" } })).toBe("/terminals?project=my+app");
    expect(buildHubUrl({ id: "t1", scope: { group: GROUP } })).toBe(`/terminals/t1?group=${GROUP}`);
    expect(buildHubUrl({ scope: { group: GROUP }, filter: { needs: true }, launch: true })).toBe(`/terminals?group=${GROUP}&needs=1&launch=1`);
  });

  it("with both words the group wins", () => {
    expect(parseHubUrl("/terminals", `project=p&group=${GROUP}`).scope).toEqual({ group: GROUP });
    expect(parseHubUrl("/terminals", "project=p&group=nothing").scope).toEqual({ project: "p" });
  });

  it("an address that names none gets the one of this tab, and null says everything on purpose", () => {
    keepScope("/terminals", "?project=kb");
    expect(buildHubUrl({ id: "t1" })).toBe("/terminals/t1?project=kb");
    expect(buildHubUrl({ filter: { needs: true } })).toBe("/terminals?project=kb&needs=1");
    expect(buildHubUrl({ id: "t1", scope: null })).toBe("/terminals/t1");
    expect(buildHubUrl({ scope: { group: GROUP } })).toBe(`/terminals?group=${GROUP}`);
    // Reading an address never takes the remembered one.
    expect(parseHubUrl("/terminals/t1", "").scope).toBeNull();
  });
});

describe("parseHubUrl", () => {
  const D: HubUrl = {
    id: null,
    scope: null,
    filter: { harness: null, needs: false },
    launch: false,
    resume: null,
    anyway: false,
    past: false,
    from: null,
  };
  it("parses the grammar", () => {
    expect(parseHubUrl("/terminals", "")).toEqual(D);
    expect(parseHubUrl("/terminals/", "?needs=1").filter.needs).toBe(true);
    expect(parseHubUrl("/terminals/abc", "project=p&harness=codex&needs=1")).toEqual({
      id: "abc",
      scope: { project: "p" },
      filter: { harness: "codex", needs: true },
      launch: false,
      resume: null,
      anyway: false,
      past: false,
      from: null,
    });
    expect(parseHubUrl("/terminals", new URLSearchParams("launch=1&resume=s1")).resume).toBe("s1");
    expect(parseHubUrl("/terminals", "launch=1&resume=s1").anyway).toBe(false);
    expect(parseHubUrl("/terminals", "launch=1&resume=s1&anyway=1").anyway).toBe(true);
    for (const q of ["launch=1&anyway=1", "resume=s1&anyway=1", "launch=1&resume=s1&anyway=yes"]) {
      expect(parseHubUrl("/terminals", q).anyway, q).toBe(false);
    }
    expect(parseHubUrl("/terminals", "launch=1&past=1").past).toBe(true);
    expect(parseHubUrl("/terminals", "launch=1&past=1&resume=s1").past).toBe(false);
    expect(parseHubUrl("/terminals", "past=1").past).toBe(false);
    expect(parseHubUrl("/terminals", "launch=1&from=t1").from).toBe("t1");
    for (const q of ["from=t1", "launch=1&resume=s1&from=t1", "launch=1&past=1&from=t1", "launch=1&from=../etc", "launch=1&from=T1"]) {
      expect(parseHubUrl("/terminals", q).from, q).toBeNull();
    }
  });
  it("degrades malformed input to defaults", () => {
    expect(parseHubUrl("/elsewhere/abc", "")).toEqual(D);
    expect(parseHubUrl("/terminals/ABC", "")).toEqual(D);
    expect(parseHubUrl("/terminals/a/b", "")).toEqual(D);
    expect(parseHubUrl("/terminals/new", "").id).toBe("new"); // a valid id shape; the route decides
    expect(parseHubUrl("/terminals", "needs=yes&launch=true&harness=zzz").filter).toEqual(D.filter);
    expect(parseHubUrl("/terminals", "resume=s1").resume).toBeNull();
    expect(parseHubUrl("/terminals", "launch=1&resume=a b").resume).toBeNull();
    expect(parseHubUrl("/terminals", "project=a%00b").scope).toBeNull();
    expect(parseHubUrl("/terminals", "project=" + "x".repeat(300)).scope).toBeNull();
    for (const bad of ["g_12", "g_0123456789AB", "g_0123456789abc", "x_0123456789ab", ""]) {
      expect(parseHubUrl("/terminals", `group=${bad}`).scope, bad).toBeNull();
    }
  });
  it("first of a repeated param wins", () => {
    expect(parseHubUrl("/terminals", "harness=omp&harness=codex").filter.harness).toBe("omp");
  });

  const hostile: Array<[unknown, unknown]> = [
    ["", ""], ["/", "?"], ["//terminals", "x"], ["/terminals//", "&&&"], ["/terminals/%", "%"],
    ["/terminals/%zz", "project=%zz&resume=%E0%A4%A"], ["/terminals/\u0000", "\u0000"],
    ["/terminals/" + "a".repeat(100000), "project=" + "b".repeat(100000)],
    [null, null], [undefined, undefined], [42, 42], [{}, []], [[], {}], [Symbol.iterator, 1],
    ["/terminals", "launch=1&resume=" + "r".repeat(1e5)], ["/terminals", "=&=&=="],
    ["/terminals", "needs=1&needs=0&needs"], ["/Terminals", ""], ["/terminals/-a", ""],
    ["/terminals?x", "?"], ["/terminals#a", ""], ["\n/terminals", "\n"], ["/terminals/a\n", ""],
    ["/terminals", "project[]=a"], ["/terminals", "__proto__=x&constructor=y"],
    ["/terminals", "launch=1&resume=__proto__"], ["/terminals", "%FF%FE"], ["/terminals", "a=b;c=d"],
    ["/terminals", "launch=1&resume=../../etc/passwd"], ["/terminals", "harness=../../x"],
    ["/terminals", "\ud800"], ["/terminals/\ud800", ""], ["/terminals", "+++"],
  ];
  it("is total over hostile inputs", () => {
    expect(hostile.length).toBeGreaterThanOrEqual(30);
    for (const [p, s] of hostile) {
      expect(() => parseHubUrl(p as string, s as string)).not.toThrow();
      const r = parseHubUrl(p as string, s as string);
      expect(Object.keys(r).sort()).toEqual(["anyway", "filter", "from", "id", "launch", "past", "resume", "scope"]);
    }
  });
  it("is total over 500 seeded random strings", () => {
    let seed = 12345;
    const rnd = (): number => {
      seed = (seed * 1664525 + 1013904223) >>> 0;
      return seed / 2 ** 32;
    };
    const alphabet = "abcXYZ019-._~%/?&=+# \u0000\né😀\\<>'\"";
    const str = (): string => {
      let s = "";
      const n = Math.floor(rnd() * 40);
      for (let i = 0; i < n; i++) s += alphabet[Math.floor(rnd() * alphabet.length)];
      return s;
    };
    for (let i = 0; i < 500; i++) {
      const p = rnd() < 0.5 ? "/terminals/" + str() : str();
      const s = rnd() < 0.5 ? "launch=1&resume=" + str() + "&" + str() : str();
      expect(() => parseHubUrl(p, s)).not.toThrow();
    }
  });

  it("H4: no cwd and no unknown harness survives an adversarial query", () => {
    const qs = [
      "launch=1&resume=x&cwd=/etc&harness=../../x",
      "cwd=/etc&launch=1&resume=x&harness=evil",
      "launch=1&resume=x&cwd=%2Fetc%2Fpasswd&harness=claude;rm",
      "project=/etc&launch=1&cwd=/root",
    ];
    for (const q of qs) {
      const r = parseHubUrl("/terminals", q);
      const ser = JSON.stringify(r);
      expect(ser).not.toContain("/etc");
      expect(ser).not.toContain("/root");
      expect(ser).not.toContain("evil");
      expect(ser).not.toContain("..");
      expect(ser).not.toContain("cwd");
      expect(r.filter.harness === null || r.filter.harness === "claude").toBe(true);
      expect(buildHubUrl(r)).not.toMatch(/cwd|evil|\.\./);
    }
  });
});

describe("round trip", () => {
  it("parse(build(u)) equals the normalised u", () => {
    const ids = [null, "a", "term-1", "x".repeat(32)];
    const scopes: (Scope | null)[] = [null, { project: "app" }, { project: "my app" }, { project: "a&b=c" }, { project: "é" }, { group: "g_0123456789ab" }];
    const harnesses = [null, "claude", "omp"];
    const resumes = [null, "s1", "sess.1-a_b"];
    let n = 0;
    for (const id of ids)
      for (const scope of scopes)
        for (const harness of harnesses)
          for (const needs of [false, true])
            for (const launch of [false, true])
              for (const [resume, past] of [...resumes.map((r) => [r, false] as const), [null, true] as const, ["s1", true] as const])
              for (const from of [null, "t1"]) {
                const u: HubUrl = { id, scope, filter: { harness, needs }, launch, resume, anyway: false, past, from };
                const url = buildHubUrl(u);
                const [path, search = ""] = url.split("?");
                const expected: HubUrl = {
                  ...u,
                  resume: launch ? resume : null,
                  past: launch && past && resume === null,
                  from: launch && !past && resume === null ? from : null,
                };
                expect(parseHubUrl(path, search)).toEqual(expected);
                n++;
              }
    expect(n).toBe(4 * 6 * 3 * 2 * 2 * 5 * 2);
  });
});

describe("id grammar agrees with openTermParam", () => {
  it("on a corpus", () => {
    const corpus = [
      "a", "0", "abc-1", "-a", "A", "a_b", "a b", "", "a".repeat(32), "a".repeat(33), "ab/c",
      "é", "a.b", "1-2-3", "z".repeat(31), "a\n", "new",
    ];
    for (const c of corpus) {
      const viaParam = openTermParam(c);
      expect(parseHubUrl(`/terminals/${c}`, "").id).toBe(c.includes("/") ? null : viaParam);
      expect(buildHubUrl({ id: c })).toBe(viaParam === null ? "/terminals" : `/terminals/${c}`);
    }
  });
});
