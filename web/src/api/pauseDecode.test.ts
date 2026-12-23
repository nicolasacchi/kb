import { describe, expect, it } from "vitest";
import { decodeEnded, decodeMemoryFacts, decodePausing, decodeTermMemory } from "./pauseDecode";
import { decodeTermRow } from "./terms";
import { resumeErrorFrom } from "./pause";

const goodEnded = {
  reason: "paused_memory",
  by: "policy",
  at_unix: 1000,
  idle_secs: 7800,
  freed_bytes_est: 4800000000,
  memory: { peak_bytes: 5, anon_bytes: 4, swap_bytes: 1 },
  capture_flushed: true,
  dirty_cwd: false,
  resume: { available: true, harness: "claude", cwd: "/w/a", resume_sid: "sid-1" },
};

describe("decodeEnded", () => {
  it("reads a well-formed fact", () => {
    const e = decodeEnded(goodEnded);
    expect(e?.reason).toBe("paused_memory");
    expect(e?.idle_secs).toBe(7800);
    expect(e?.resume).toEqual({ available: true, harness: "claude", cwd: "/w/a", resume_sid: "sid-1" });
  });
  it("a hostile value is never a throw and never an invented Resume", () => {
    for (const bad of [null, undefined, 3, "x", [], true]) expect(decodeEnded(bad)).toBeNull();
    const e = decodeEnded({ reason: 5, by: {}, at_unix: "no", idle_secs: -4, freed_bytes_est: Number.NaN, resume: "yes" });
    expect(e).not.toBeNull();
    expect(e?.reason).toBe("unknown");
    expect(e?.by).toBe("unknown");
    expect(e?.at_unix).toBe(0);
    expect(e?.idle_secs).toBeUndefined();
    expect(e?.freed_bytes_est).toBeUndefined();
    expect(e?.resume.available).toBe(false);
  });
  it("an enum this build does not know reads as unknown (forward compatible)", () => {
    const e = decodeEnded({ ...goodEnded, reason: "frozen_by_aliens", by: "somebody", resume: { available: false, unavailable: "new_reason", harness: "claude", cwd: "" } });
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
  it("a window needs a deadline", () => {
    expect(decodePausing({ deadline_unix: 50, by: "operator" })).toEqual({ deadline_unix: 50, by: "operator" });
    expect(decodePausing({ by: "policy" })).toBeNull();
    expect(decodePausing(null)).toBeNull();
    expect(decodePausing({ deadline_unix: -1 })).toBeNull();
  });
  it("facts default to zero", () => {
    expect(decodeMemoryFacts({ current_bytes: 5 })?.current_bytes).toBe(5);
    expect(decodeMemoryFacts({ current_bytes: "5" })?.current_bytes).toBe(0);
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
      candidates: [{ id: "a", idle_secs: 9, anon_bytes: 8, status: "eligible" }, { idle_secs: 1 }, 7, { id: "b", status: "weird" }],
      last_acts: [{ at_unix: 5, term: "a", outcome: "would_pause" }, { term: "" }, null],
      would_pause_7d: 4,
    });
    expect(m?.mode).toBe("dry_run");
    expect(m?.candidates.map((c) => c.id)).toEqual(["a", "b"]);
    expect(m?.candidates[1].status).toBe("unknown");
    expect(m?.last_acts).toHaveLength(1);
    expect(m?.mem_total_bytes).toBe(4000);
  });
  it("an absent or zero total stays absent; a non-object is null; an unknown mode is off", () => {
    expect(decodeTermMemory({ mem_total_bytes: 0 })?.mem_total_bytes).toBeUndefined();
    expect(decodeTermMemory([])).toBeNull();
    expect(decodeTermMemory(null)).toBeNull();
    const m = decodeTermMemory({ mode: "turbo", state: "boiling", candidates: "no" });
    expect(m?.mode).toBe("off");
    expect(m?.state).toBe("unknown");
    expect(m?.candidates).toEqual([]);
  });
});

describe("decodeTermRow carries the new facts", () => {
  const base = { id: "t1", harness: "claude", cwd: "/w/a", started_unix: 1, pane_dead: false, stale: false, conf_version: 1 };
  it("a row with ended and pausing keeps them", () => {
    const r = decodeTermRow({ ...base, ended: goodEnded, pausing: { deadline_unix: 9, by: "policy" }, keep_running: true });
    expect(r?.ended?.reason).toBe("paused_memory");
    expect(r?.pausing?.deadline_unix).toBe(9);
    expect(r?.keep_running).toBe(true);
  });
  it("an older daemon's row has none of them", () => {
    const r = decodeTermRow(base);
    expect(r?.ended).toBeUndefined();
    expect(r?.pausing).toBeUndefined();
    expect(r?.keep_running).toBeUndefined();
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
  });
  it("anything else is other, and a bodiless failure keeps the status line", () => {
    expect(resumeErrorFrom(500, null, "Server Error").kind).toBe("other");
    expect(resumeErrorFrom(500, null, "Server Error").message).toBe("500 Server Error");
    expect(resumeErrorFrom(500, "garbage", "x").kind).toBe("other");
  });
});
