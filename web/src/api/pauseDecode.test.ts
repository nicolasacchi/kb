import { describe, expect, it } from "vitest";
import { decodeEnded, decodeMemoryFacts, decodePausing, decodeTermMemory } from "./pauseDecode";
import { decodeTermRow } from "./terms";
import { resumeErrorFrom } from "./pause";

const goodEnded = {
  reason: "paused_memory",
  by: "policy",
  at_unix: 1000,
  exit_status: null,
  forced: null,
  idle_secs: 7800,
  freed_bytes_est: 4800000000,
  memory: { peak_bytes: 5, anon_bytes: 4, swap_bytes: 1 },
  capture_flushed: true,
  dirty_cwd: false,
  resume: { available: true, unavailable: null, harness: "claude", cwd: "/w/a", renderer: null, resume_sid: "sid-1" },
};

describe("decodeEnded", () => {
  it("reads a well-formed fact", () => {
    const e = decodeEnded(goodEnded);
    expect(e?.reason).toBe("paused_memory");
    expect(e?.idle_secs).toBe(7800);
    expect(e?.resume).toEqual({ available: true, unavailable: null, harness: "claude", cwd: "/w/a", renderer: null, resume_sid: "sid-1" });
    expect(e?.exit_status).toBeNull();
  });
  it("a hostile value is never a throw and never an invented Resume", () => {
    for (const bad of [null, undefined, 3, "x", [], true]) expect(decodeEnded(bad)).toBeNull();
    const e = decodeEnded({ reason: 5, by: {}, at_unix: "no", idle_secs: -4, freed_bytes_est: Number.NaN, resume: "yes" });
    expect(e).not.toBeNull();
    expect(e?.reason).toBe("unknown");
    expect(e?.by).toBe("unknown");
    expect(e?.at_unix).toBe(0);
    expect(e?.idle_secs).toBeNull();
    expect(e?.freed_bytes_est).toBeNull();
    expect(e?.resume.available).toBe(false);
  });
  it("an enum this build does not know reads as unknown (forward compatible)", () => {
    const e = decodeEnded({ ...goodEnded, reason: "frozen_by_aliens", by: "somebody", resume: { available: false, unavailable: "new_reason", harness: "claude", cwd: null } });
    expect(e?.reason).toBe("unknown");
    expect(e?.by).toBe("unknown");
    expect(e?.resume.unavailable).toBe("unknown");
  });
  it("only a literal true makes Resume available", () => {
    expect(decodeEnded({ ...goodEnded, resume: { available: "true", harness: "claude", cwd: "/" } })?.resume.available).toBe(false);
    expect(decodeEnded({ ...goodEnded, resume: {} })?.resume.available).toBe(false);
  });
});

describe("decodePausing and decodeMemoryFacts", () => {
  it("a window needs a deadline and names its phase", () => {
    expect(decodePausing({ phase: "planned", deadline_unix: 50, by: "operator" })).toEqual({ phase: "planned", deadline_unix: 50, by: "operator" });
    expect(decodePausing({ phase: "pausing", deadline_unix: 50, by: "policy" })?.phase).toBe("pausing");
    expect(decodePausing({ phase: "melting", deadline_unix: 50, by: "policy" })?.phase).toBe("unknown");
    expect(decodePausing({ by: "policy" })).toBeNull();
    expect(decodePausing(null)).toBeNull();
    expect(decodePausing({ deadline_unix: -1 })).toBeNull();
  });
  it("a row with no readable current size carries no memory facts", () => {
    expect(decodeMemoryFacts({ current_bytes: 5 })?.current_bytes).toBe(5);
    expect(decodeMemoryFacts({ current_bytes: "5" })).toBeNull();
    expect(decodeMemoryFacts("x")).toBeNull();
  });
});

describe("decodeTermMemory", () => {
  it("decodes the page and drops rows it cannot name", () => {
    const m = decodeTermMemory({
      mode: "dry_run",
      state: "tight",
      brake: true,
      nothing_idle: false,
      psi_full_avg10: 12.5,
      swap_pct: 80,
      mem_available_bytes: 1000,
      mem_total_bytes: 4000,
      sessions: 3,
      candidates: [
        { id: "a", harness: "claude", idle_secs: 9, anon_bytes: 8, eligible: true, veto: null },
        { idle_secs: 1 },
        7,
        { id: "b", eligible: false, veto: "weird" },
      ],
      last_acts: [{ at_unix: 5, term: "a", kind: "would_pause", by: "policy", idle_secs: null, freed_bytes_est: null }, { term: "" }, null],
      would_pause_7d: 4,
    });
    expect(m?.mode).toBe("dry_run");
    expect(m?.candidates.map((c) => c.id)).toEqual(["a", "b"]);
    expect(m?.candidates[0]?.veto).toBeNull();
    expect(m?.candidates[1]?.veto).toBe("unknown");
    expect(m?.candidates[1]?.eligible).toBe(false);
    expect(m?.last_acts).toHaveLength(1);
    expect(m?.mem_total_bytes).toBe(4000);
    expect(m && ("at_risk" in m || "near_limit" in m)).toBe(false);
    const tight = decodeTermMemory({
      state: "tight",
      at_risk: { id: "a", bytes: 7 },
      near_limit: [{ id: "a", bytes: 8, limit_bytes: 10 }, { id: "b", bytes: 8 }, { bytes: 8, limit_bytes: 10 }],
    });
    expect(tight?.at_risk).toEqual({ id: "a", bytes: 7 });
    expect(tight?.near_limit).toEqual([{ id: "a", bytes: 8, limit_bytes: 10 }]);
    expect(decodeTermMemory({ state: "tight", at_risk: { bytes: 7 } })?.at_risk).toBeUndefined();
  });
  it("notify is off only when the daemon says so", () => {
    expect(decodeTermMemory({ state: "calm", notify: false })?.notify).toBe(false);
    expect(decodeTermMemory({ state: "calm", notify: true })?.notify).toBe(true);
    expect(decodeTermMemory({ state: "calm" })?.notify).toBe(true);
  });
  it("the vetoes for a watched and a refused terminal are known words", () => {
    const veto = (word: string) => decodeTermMemory({ state: "calm", candidates: [{ id: "a", veto: word }] })?.candidates[0]?.veto;
    expect(veto("viewed")).toBe("viewed");
    expect(veto("recently_refused")).toBe("recently_refused");
  });
  it("an unreadable reading stays null, never 0", () => {
    const m = decodeTermMemory({ state: "calm", mem_total_bytes: 0, psi_full_avg10: null, swap_pct: "x" });
    expect(m?.mem_total_bytes).toBeNull();
    expect(m?.psi_full_avg10).toBeNull();
    expect(m?.swap_pct).toBeNull();
    expect(m?.mem_available_bytes).toBeNull();
  });
  it("a non-object is null; an unknown mode is off; an unknown state is not drawn (never calm)", () => {
    expect(decodeTermMemory([])).toBeNull();
    expect(decodeTermMemory(null)).toBeNull();
    expect(decodeTermMemory({ mode: "turbo", state: "boiling", candidates: "no" })).toBeNull();
    const m = decodeTermMemory({ mode: "turbo", state: "rising", candidates: "no" });
    expect(m?.mode).toBe("off");
    expect(m?.candidates).toEqual([]);
  });
});

describe("decodeTermRow carries the new facts", () => {
  const base = { id: "t1", harness: "claude", cwd: "/w/a", started_unix: 1, pane_dead: false, stale: false, conf_version: 1 };
  it("a row with ended and pausing keeps them", () => {
    const r = decodeTermRow({ ...base, ended: goodEnded, pausing: { phase: "planned", deadline_unix: 9, by: "policy" }, keep_running: true, unresponsive: true });
    expect(r?.ended?.reason).toBe("paused_memory");
    expect(r?.pausing?.deadline_unix).toBe(9);
    expect(r?.keep_running).toBe(true);
    expect(r?.pausing?.phase).toBe("planned");
    expect(r?.unresponsive).toBe(true);
  });
  it("keeps the project of its folder, and only when it is a name", () => {
    expect(decodeTermRow({ ...base, project: "kb" })?.project).toBe("kb");
    for (const project of [undefined, null, "", 7]) expect(decodeTermRow({ ...base, project })?.project).toBeUndefined();
  });
  it("keeps where its folder stands in git, and nothing that is not of that shape", () => {
    const place = { main: "/w/My_App", root: "/t/login", copy: "login", branch: "fix/login" };
    const row = decodeTermRow({ ...base, project: "shop", project_slug: "my-app", place });
    expect([row?.project_slug, row?.place]).toEqual(["my-app", place]);
    expect(decodeTermRow({ ...base, place: { main: null } })?.place).toEqual({ main: null });
    expect(decodeTermRow({ ...base, place: { main: "/w/a", copy: "", branch: 7 } })?.place).toEqual({ main: "/w/a" });
    for (const odd of [undefined, null, "x", {}, { main: 7 }]) expect(decodeTermRow({ ...base, place: odd })?.place).toBeUndefined();
    expect(decodeTermRow({ ...base, project_slug: "" })?.project_slug).toBeUndefined();
  });
  it("an older daemon's row has none of them", () => {
    const r = decodeTermRow(base);
    expect(r?.ended).toBeUndefined();
    expect(r?.pausing).toBeUndefined();
    expect(r?.keep_running).toBeUndefined();
    expect(r?.unresponsive).toBeUndefined();
  });
  it("a hostile ended value does not lose the row", () => {
    const r = decodeTermRow({ ...base, ended: "gone", pausing: 7, memory: [] });
    expect(r?.id).toBe("t1");
    expect(r?.ended).toBeUndefined();
  });
});

describe("resumeErrorFrom", () => {
  it("maps typed refusals by their problem tail", () => {
    const cwd = resumeErrorFrom(409, { type: "urn:kb:errors:resume-cwd-missing", detail: "gone" }, "Conflict");
    expect(cwd.kind).toBe("cwd_missing");
    expect(cwd.message).toBe("gone");
    const un = resumeErrorFrom(409, { type: "urn:kb:errors:resume-unavailable", reason: "no_sid" }, "Conflict");
    expect(un.kind).toBe("unavailable");
    expect(un.reason).toBe("no_sid");
    expect(resumeErrorFrom(409, { type: "urn:kb:errors:resume-unavailable", reason: "brand_new" }, "x").reason).toBe("unknown");
    expect(resumeErrorFrom(409, { type: "urn:kb:errors:runner-too-old", detail: "update the runner" }, "x").kind).toBe("runner_too_old");
  });
  it("anything else is other, and a bodiless failure keeps the status line", () => {
    expect(resumeErrorFrom(500, null, "Server Error").kind).toBe("other");
    expect(resumeErrorFrom(500, null, "Server Error").message).toBe("500 Server Error");
    expect(resumeErrorFrom(500, "garbage", "x").kind).toBe("other");
  });
});
