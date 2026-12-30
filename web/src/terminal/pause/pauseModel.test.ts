import { describe, expect, it } from "vitest";
import type { TermEnded } from "../../api/generated/TermEnded";
import type { TermPauseCandidate } from "../../api/generated/TermPauseCandidate";
import type { TermPauseVeto } from "../../api/generated/TermPauseVeto";
import type { TermMemoryView } from "../../api/generated/TermMemoryView";
import type { TermRow } from "../../api/terms";
import { endedOf, resumeOf } from "./pauseTestKit";
import { isEndedRow } from "../hub/hubActions";
import { joinHub, orderHub, type HubRow } from "../hub/termHub";
import {
  actOutcome,
  canPauseNow,
  canResume,
  canStartFresh,
  endedKind,
  endedLine,
  exitText,
  groupHub,
  pauseNeedsConfirm,
  pausedGroupOpen,
  pausingSecsLeft,
  queueRows,
  resumeAllOffered,
  resumeAllTargets,
  statusWord,
  stripModel,
  unseenKilled,
  usedPercent,
} from "./pauseModel";

const GB = 1024 ** 3;
const ended = (o: Partial<TermEnded> = {}): TermEnded => endedOf(o);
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
const mem = (o: Partial<TermMemoryView> = {}): TermMemoryView => ({
  mode: "on",
  notify: true,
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
    expect(endedKind(term("a", { ended: ended({ reason: "host_restart" }) }))).toBe("restarted");
    for (const reason of ["exited", "signal", "failed", "unknown"] as const) {
      expect(endedKind(term("a", { ended: ended({ reason }) }))).toBe("ended");
    }
  });
  it("Resume is offered whenever resume is available, except after a plain exit", () => {
    expect(canResume(term("a", { ended: ended() }))).toBe(true);
    expect(canResume(term("a", { ended: ended({ reason: "oom_kill" }) }))).toBe(true);
    for (const reason of ["signal", "failed", "host_restart", "unknown"] as const) {
      expect(canResume(term("a", { ended: ended({ reason }) }))).toBe(true);
    }
    expect(canResume(term("a", { ended: ended({ reason: "exited" }) }))).toBe(false);
    expect(canResume(term("a", { ended: ended({ reason: "signal", resume: resumeOf({ available: false, unavailable: "no_sid", resume_sid: null }) }) }))).toBe(false);
    expect(canResume(term("a", { ended: ended({ resume: resumeOf({ available: false, unavailable: "no_sid" }) }) }))).toBe(false);
    expect(canResume(term("a"))).toBe(false);
  });
  it("a holder that is not answering is never resumed or paused", () => {
    expect(canResume(term("a", { ended: ended(), unresponsive: true }))).toBe(false);
    expect(canPauseNow(term("a", { unresponsive: true }))).toBe(false);
  });
  it("Start fresh needs a known folder and a resume that is unavailable for another reason than the folder", () => {
    const r = (u: "no_sid" | "cwd_missing", cwd: string | null): TermEnded => ended({ resume: resumeOf({ available: false, unavailable: u, cwd }) });
    expect(canStartFresh(term("a", { ended: r("no_sid", "/w/a") }))).toBe(true);
    expect(canStartFresh(term("a", { ended: r("cwd_missing", "/w/a") }))).toBe(false);
    expect(canStartFresh(term("a", { ended: r("no_sid", "") }))).toBe(false);
    expect(canStartFresh(term("a", { ended: r("no_sid", null) }))).toBe(false);
    expect(canStartFresh(term("a", { ended: ended() }))).toBe(false);
  });
});

describe("rows", () => {
  it("the line of a paused and of a killed row", () => {
    const at = Math.floor(new Date(2026, 11, 23, 14, 20).getTime() / 1000);
    const now = at * 1000 + 60_000;
    expect(endedLine(term("a", { ended: ended({ at_unix: at, idle_secs: 7800, freed_bytes_est: 4.5 * GB }) }), now)).toBe(
      "Paused 14:20 · idle 2 h 10 min · freed about 4.5 GB",
    );
    expect(endedLine(term("a", { ended: ended({ reason: "oom_kill", at_unix: at, memory: { peak_bytes: 6.1 * GB, anon_bytes: 0, swap_bytes: 0 } }) }), now)).toBe(
      "Stopped by the out-of-memory killer 14:20 · was using 6.1 GB",
    );
    const restarted = term("a", { ended: ended({ reason: "host_restart", at_unix: at }) });
    expect(endedLine(restarted, now)).toBe("Ended when the machine restarted, 14:20");
    expect(endedLine(restarted, now + 86_400_000)).toBe("Ended when the machine restarted, Dec 23, 14:20");
    expect(endedLine(term("a"), now)).toBeNull();
    expect(endedLine(term("a", { ended: ended({ reason: "exited" }) }), now)).toBeNull();
  });
  it("a pause or a kill from an earlier day says the day, one from today only the time", () => {
    const at = Math.floor(new Date(2026, 11, 23, 14, 20).getTime() / 1000);
    const paused = term("a", { ended: ended({ at_unix: at, idle_secs: null, freed_bytes_est: null }) });
    const killed = term("a", { ended: ended({ reason: "oom_kill", at_unix: at, memory: null }) });
    expect(endedLine(paused, at * 1000)).toBe("Paused 14:20");
    expect(endedLine(paused, at * 1000 + 3 * 86_400_000)).toBe("Paused Dec 23, 14:20");
    expect(endedLine(killed, at * 1000 + 3 * 86_400_000)).toBe("Stopped by the out-of-memory killer Dec 23, 14:20");
    expect(exitText(3)).toBe("exited with code 3");
    expect(exitText(null)).toBe("exited");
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
  it("every group in its order; legacy ended rows stay in Ended", () => {
    const rows = hub([
      term("live"),
      term("p1", { ended: ended({ at_unix: 10 }) }),
      term("p2", { ended: ended({ at_unix: 20 }) }),
      term("k", { ended: ended({ reason: "oom_kill" }) }),
      term("r", { ended: ended({ reason: "host_restart" }) }),
      term("dead", { pane_dead: true }),
      term("exited", { ended: ended({ reason: "exited" }) }),
    ]);
    const g = groupHub(rows, isEndedRow);
    expect(g.live.map((r) => r.term.id)).toEqual(["live"]);
    expect(g.paused.map((r) => r.term.id)).toEqual(["p2", "p1"]);
    expect(g.killed.map((r) => r.term.id)).toEqual(["k"]);
    expect(g.restarted.map((r) => r.term.id)).toEqual(["r"]);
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
    expect(pausingSecsLeft(term("a", { pausing: { phase: "planned", deadline_unix: sec + 18, by: "policy" } }), now)).toBe(18);
    expect(pausingSecsLeft(term("a", { pausing: { phase: "planned", deadline_unix: sec - 5, by: "policy" } }), now)).toBe(0);
    // A pause already in flight has no warn window to count down.
    expect(pausingSecsLeft(term("a", { pausing: { phase: "pausing", deadline_unix: sec + 18, by: "operator" } }), now)).toBeNull();
  });
});

describe("Resume all", () => {
  it("targets only resumable paused rows, in order", () => {
    const rows = hub([
      term("a", { ended: ended({ at_unix: 30 }) }),
      term("b", { ended: ended({ at_unix: 20, resume: resumeOf({ available: false, unavailable: "no_sid", cwd: "" }) }) }),
      term("c", { ended: ended({ at_unix: 10 }) }),
    ]);
    expect(resumeAllTargets(groupHub(rows, isEndedRow).paused)).toEqual(["a", "c"]);
  });
  it("is offered only while calm and with two or more targets", () => {
    expect(resumeAllOffered(mem(), ["a", "b"])).toBe(true);
    expect(resumeAllOffered(mem(), ["a"])).toBe(false);
    expect(resumeAllOffered(mem({ state: "rising" }), ["a", "b"])).toBe(false);
    expect(resumeAllOffered(mem({ state: "tight" }), ["a", "b"])).toBe(false);
    expect(resumeAllOffered(null, ["a", "b"])).toBe(false);
  });
});

describe("the pressure strip", () => {
  it("calm names usage, free memory and sessions", () => {
    const m = stripModel(mem());
    expect(m.tone).toBe("calm");
    expect(m.text).toBe("Memory 71% used · 18 GB free · 12 sessions");
    expect(usedPercent(mem({ mem_total_bytes: null }))).toBeNull();
    expect(usedPercent(mem({ mem_available_bytes: null }))).toBeNull();
    // Unreadable pressure facts draw no percentage and no free figure; they are never 0.
    expect(stripModel(mem({ mem_total_bytes: null, mem_available_bytes: null })).text).toBe("Memory · 12 sessions");
    expect(stripModel(mem({ mem_total_bytes: null })).text).toBe("Memory · 18 GB free · 12 sessions");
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
    const c = (id: string, veto: TermPauseCandidate["veto"]): TermPauseCandidate => ({
      id,
      harness: "claude",
      idle_secs: 1,
      anon_bytes: 1,
      eligible: veto === null,
      veto,
    });
    const q = queueRows([c("a", "working"), c("b", null), c("c", "keep_running"), c("d", null), c("e", "blocked")]);
    expect(q.map((x) => x.id)).toEqual(["b", "d", "a"]);
  });
});

describe("candidate chips", () => {
  it("every veto word has its own chip and a foreign one reads not known", () => {
    const vetoes: TermPauseVeto[] = [
      "shell", "keep_running", "already_paused", "not_observed", "working", "blocked", "needs_count", "background_running",
      "dispatch_in_flight", "draft_queued", "viewed", "recently_active", "not_saved", "too_new", "recently_resumed", "recently_refused", "no_resume", "small_gain", "unknown",
    ];
    const words = vetoes.map((veto) => statusWord({ eligible: false, veto }));
    expect(words.every((w) => w !== "")).toBe(true);
    expect(statusWord({ eligible: true, veto: null })).toBe("eligible");
    expect(statusWord({ eligible: false, veto: "unknown" })).toBe("not known");
  });
  it("a ledger kind maps to its outcome", () => {
    expect(actOutcome("pause")).toBe("paused");
    expect(actOutcome("would_pause")).toBe("would_pause");
    expect(actOutcome("pause_cancelled")).toBe("cancelled");
    expect(actOutcome("pause_failed")).toBe("failed");
    expect(actOutcome("remove")).toBe("unknown");
  });
});

describe("manual pause", () => {
  it("only a live row of a known harness can be paused", () => {
    expect(canPauseNow(term("a"))).toBe(true);
    expect(canPauseNow(term("a", { ended: ended() }))).toBe(false);
    expect(canPauseNow(term("a", { pausing: { phase: "planned", deadline_unix: 1, by: "policy" } }))).toBe(false);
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
    // The live row wins over what the list still says.
    expect(pauseNeedsConfirm({ state: "working", blocked: true }, "waiting", false)).toBe(false);
    expect(pauseNeedsConfirm({ state: "waiting", blocked: false }, "waiting", true)).toBe(true);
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
