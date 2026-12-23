import { describe, expect, it } from "vitest";
import type { Ended } from "../../api/generated/Ended";
import type { TermMemoryResponse } from "../../api/generated/TermMemoryResponse";
import type { TermRow } from "../../api/terms";
import { isEndedRow } from "../hub/hubActions";
import { joinHub, orderHub, type HubRow } from "../hub/termHub";
import {
  canPauseNow,
  canResume,
  canStartFresh,
  endedKind,
  endedLine,
  groupHub,
  pauseNeedsConfirm,
  pausedGroupOpen,
  pausingSecsLeft,
  queueRows,
  resumeAllOffered,
  resumeAllTargets,
  stripModel,
  unseenKilled,
  usedPercent,
} from "./pauseModel";

const GB = 1024 ** 3;
const ended = (o: Partial<Ended> = {}): Ended => ({
  reason: "paused_memory",
  by: "policy",
  at_unix: 1_000_000,
  resume: { available: true, harness: "claude", cwd: "/w/a", resume_sid: "sid-1" },
  ...o,
});
const term = (id: string, o: Partial<TermRow> = {}): TermRow => ({
  id,
  harness: "claude",
  cwd: "/w/a",
  started_unix: 100,
  resume_sid: null,
  pane_pid: null,
  cols: null,
  rows: null,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  session_id: null,
  ...o,
});
const hub = (terms: TermRow[]): HubRow[] => orderHub(joinHub(terms, [], { labels: {}, pins: new Set() })).rows;
const mem = (o: Partial<TermMemoryResponse> = {}): TermMemoryResponse => ({
  mode: "on",
  state: "calm",
  brake: false,
  nothing_idle: false,
  psi_full_avg10: 0,
  swap_pct: 10,
  mem_available_bytes: 18 * GB,
  mem_total_bytes: 62 * GB,
  sessions: 12,
  candidates: [],
  last_acts: [],
  would_pause_7d: 0,
  ...o,
});

describe("the kind of a row is the reason, never a missing process", () => {
  it("branches on ended.reason only", () => {
    expect(endedKind(term("a"))).toBeNull();
    expect(endedKind(term("a", { pane_dead: true }))).toBeNull();
    expect(endedKind(term("a", { stale: true }))).toBeNull();
    expect(endedKind(term("a", { ended: ended({ reason: "paused_memory" }) }))).toBe("paused");
    expect(endedKind(term("a", { ended: ended({ reason: "paused_manual" }) }))).toBe("paused");
    expect(endedKind(term("a", { ended: ended({ reason: "oom_kill" }) }))).toBe("killed");
    for (const reason of ["exited", "signal", "failed", "unknown"] as const) {
      expect(endedKind(term("a", { ended: ended({ reason }) }))).toBe("ended");
    }
  });
  it("Resume is for paused and killed rows whose resume says available", () => {
    expect(canResume(term("a", { ended: ended() }))).toBe(true);
    expect(canResume(term("a", { ended: ended({ reason: "oom_kill" }) }))).toBe(true);
    expect(canResume(term("a", { ended: ended({ reason: "exited" }) }))).toBe(false);
    expect(canResume(term("a", { ended: ended({ resume: { available: false, unavailable: "no_sid", harness: "claude", cwd: "/w/a" } }) }))).toBe(false);
    expect(canResume(term("a"))).toBe(false);
  });
  it("Start fresh needs a known folder and a resume that is unavailable for another reason than the folder", () => {
    const r = (u: "no_sid" | "cwd_missing", cwd: string): Ended => ended({ resume: { available: false, unavailable: u, harness: "claude", cwd } });
    expect(canStartFresh(term("a", { ended: r("no_sid", "/w/a") }))).toBe(true);
    expect(canStartFresh(term("a", { ended: r("cwd_missing", "/w/a") }))).toBe(false);
    expect(canStartFresh(term("a", { ended: r("no_sid", "") }))).toBe(false);
    expect(canStartFresh(term("a", { ended: ended() }))).toBe(false);
  });
});

describe("rows", () => {
  it("the line of a paused and of a killed row", () => {
    const at = Math.floor(new Date(2026, 11, 23, 14, 20).getTime() / 1000);
    expect(endedLine(term("a", { ended: ended({ at_unix: at, idle_secs: 7800, freed_bytes_est: 4.5 * GB }) }))).toBe(
      "Paused 14:20 · idle 2 h 10 min · freed about 4.5 GB",
    );
    expect(endedLine(term("a", { ended: ended({ reason: "oom_kill", at_unix: at, memory: { peak_bytes: 6.1 * GB, anon_bytes: 0, swap_bytes: 0 } }) }))).toBe(
      "Stopped by the out-of-memory killer 14:20 · was using 6.1 GB",
    );
    expect(endedLine(term("a"))).toBeNull();
    expect(endedLine(term("a", { ended: ended({ reason: "exited" }) }))).toBeNull();
  });
  it("an ended row is in the Ended tier whatever the pane says, newest ended first", () => {
    const rows = hub([
      term("old", { ended: ended({ at_unix: 100 }) }),
      term("new", { ended: ended({ at_unix: 900 }) }),
      term("live"),
    ]);
    expect(rows.map((r) => r.term.id)).toEqual(["live", "new", "old"]);
    expect(rows.every((r) => (r.term.ended !== undefined) === isEndedRow(r))).toBe(true);
  });
  it("four groups, each in order; legacy ended rows stay in Ended", () => {
    const rows = hub([
      term("live"),
      term("p1", { ended: ended({ at_unix: 10 }) }),
      term("p2", { ended: ended({ at_unix: 20 }) }),
      term("k", { ended: ended({ reason: "oom_kill" }) }),
      term("dead", { pane_dead: true }),
      term("exited", { ended: ended({ reason: "exited" }) }),
    ]);
    const g = groupHub(rows, isEndedRow);
    expect(g.live.map((r) => r.term.id)).toEqual(["live"]);
    expect(g.paused.map((r) => r.term.id)).toEqual(["p2", "p1"]);
    expect(g.killed.map((r) => r.term.id)).toEqual(["k"]);
    expect(g.ended.map((r) => r.term.id).sort()).toEqual(["dead", "exited"]);
  });
  it("the paused group opens while any row is under 24 h old", () => {
    const now = 2_000_000_000_000;
    const sec = Math.floor(now / 1000);
    const fresh = hub([term("a", { ended: ended({ at_unix: sec - 3600 }) })]);
    const old = hub([term("a", { ended: ended({ at_unix: sec - 90_000 }) })]);
    expect(pausedGroupOpen(fresh, now)).toBe(true);
    expect(pausedGroupOpen(old, now)).toBe(false);
  });
  it("warn-window seconds clamp at zero and are null outside a window", () => {
    const now = 1_000_000_000_000;
    const sec = Math.floor(now / 1000);
    expect(pausingSecsLeft(term("a"), now)).toBeNull();
    expect(pausingSecsLeft(term("a", { pausing: { deadline_unix: sec + 18, by: "policy" } }), now)).toBe(18);
    expect(pausingSecsLeft(term("a", { pausing: { deadline_unix: sec - 5, by: "policy" } }), now)).toBe(0);
  });
});

describe("Resume all", () => {
  it("targets only resumable paused rows, in order", () => {
    const rows = hub([
      term("a", { ended: ended({ at_unix: 30 }) }),
      term("b", { ended: ended({ at_unix: 20, resume: { available: false, unavailable: "no_sid", harness: "claude", cwd: "" } }) }),
      term("c", { ended: ended({ at_unix: 10 }) }),
    ]);
    expect(resumeAllTargets(groupHub(rows, isEndedRow).paused)).toEqual(["a", "c"]);
  });
  it("is offered only while calm and with two or more targets", () => {
    expect(resumeAllOffered(mem(), ["a", "b"])).toBe(true);
    expect(resumeAllOffered(mem(), ["a"])).toBe(false);
    expect(resumeAllOffered(mem({ state: "rising" }), ["a", "b"])).toBe(false);
    expect(resumeAllOffered(mem({ state: "tight" }), ["a", "b"])).toBe(false);
    expect(resumeAllOffered(mem({ state: "unknown" }), ["a", "b"])).toBe(false);
    expect(resumeAllOffered(null, ["a", "b"])).toBe(false);
  });
});

describe("the pressure strip", () => {
  it("calm names usage, free memory and sessions", () => {
    const m = stripModel(mem());
    expect(m.tone).toBe("calm");
    expect(m.text).toBe("Memory 71% used · 18 GB free · 12 sessions");
    expect(usedPercent(mem({ mem_total_bytes: undefined }))).toBeNull();
    expect(stripModel(mem({ mem_total_bytes: undefined })).text).toBe("Memory · 18 GB free · 12 sessions");
  });
  it("rising and tight, by mode", () => {
    expect(stripModel(mem({ state: "rising" })).text).toBe("Memory is getting tight");
    expect(stripModel(mem({ state: "tight", mode: "on" })).text).toBe("Memory is tight · pausing idle sessions");
    expect(stripModel(mem({ state: "tight", mode: "dry_run" })).text).toBe("Memory is tight · Show only mode, nothing is paused");
    expect(stripModel(mem({ state: "tight", mode: "off" })).text).toBe("Memory is tight");
  });
  it("the brake is said in words", () => {
    expect(stripModel(mem({ brake: true, state: "tight" })).brake).not.toBeNull();
    expect(stripModel(mem()).brake).toBeNull();
  });
  it("the queue shows at most three rows, eligible first", () => {
    const c = (id: string, status: "eligible" | "busy" | "keep_running") => ({ id, idle_secs: 1, anon_bytes: 1, status });
    const q = queueRows([c("a", "busy"), c("b", "eligible"), c("c", "keep_running"), c("d", "eligible"), c("e", "busy")]);
    expect(q.map((x) => x.id)).toEqual(["b", "d", "a"]);
  });
});

describe("manual pause", () => {
  it("only a live row of a known harness can be paused", () => {
    expect(canPauseNow(term("a"))).toBe(true);
    expect(canPauseNow(term("a", { ended: ended() }))).toBe(false);
    expect(canPauseNow(term("a", { pausing: { deadline_unix: 1, by: "policy" } }))).toBe(false);
    expect(canPauseNow(term("a", { pane_dead: true }))).toBe(false);
    expect(canPauseNow(term("a", { stale: true, harness: null }))).toBe(false);
  });
  it("a working, stalled or blocked session asks first", () => {
    expect(pauseNeedsConfirm({ state: "waiting", blocked: false })).toBe(false);
    expect(pauseNeedsConfirm({ state: "cold", blocked: false })).toBe(false);
    expect(pauseNeedsConfirm({ state: "working", blocked: false })).toBe(true);
    expect(pauseNeedsConfirm({ state: "stalled", blocked: false })).toBe(true);
    expect(pauseNeedsConfirm({ state: "waiting", blocked: true })).toBe(true);
    expect(pauseNeedsConfirm({ state: "waiting", blocked: false }, "working")).toBe(true);
    expect(pauseNeedsConfirm({ state: "waiting", blocked: false }, null, true)).toBe(true);
  });
});

describe("the tab bar mark", () => {
  it("counts killed rows not yet seen, never paused ones", () => {
    const rows = [
      term("k1", { ended: ended({ reason: "oom_kill" }) }),
      term("k2", { ended: ended({ reason: "oom_kill" }) }),
      term("p", { ended: ended() }),
      term("l"),
    ];
    expect(unseenKilled(rows, new Set())).toEqual(["k1", "k2"]);
    expect(unseenKilled(rows, new Set(["k1"]))).toEqual(["k2"]);
    expect(unseenKilled(undefined, new Set())).toEqual([]);
  });
});
