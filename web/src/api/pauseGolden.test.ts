// BPH-S3 — the daemon's pause wire as the SPA decodes it. `tests/fixtures/terms-pause-v1.json` is the golden the
// Rust side builds its rows and replies from (through the real merge function), so a row that decodes here is a row
// the daemon really sends. Every row, the memory page and every problem body go through the real decoders.
import { describe, expect, it } from "vitest";
import { canPauseNow, canResume } from "../terminal/pause/pauseModel";
import { decodeTermMemory } from "./pauseDecode";
import { CONFIRM_WORKING_TYPE, resumeErrorFrom } from "./pause";
import { decodeTermRow } from "./terms";

// The fixture is read as text by Vite (no Node typings under web/src).
const files = import.meta.glob("../../../tests/fixtures/terms-pause-v1.json", { query: "?raw", import: "default", eager: true }) as Record<
  string,
  string
>;

interface Reply {
  name: string;
  status: number;
  body?: unknown;
  problem?: Record<string, unknown>;
}
interface Fixture {
  schema: string;
  rows: { name: string; row: Record<string, unknown> }[];
  memory: { body: unknown };
  memory_with_load: { load: unknown };
  replies: Reply[];
  dispatch_refusals: string[];
  problem_reason_words: Record<string, string[]>;
}
const fixture = JSON.parse(Object.values(files)[0] ?? "null") as Fixture;
const rowOf = (name: string): Record<string, unknown> => {
  const r = fixture.rows.find((x) => x.name === name);
  if (r === undefined) throw new Error(`no golden row ${name}`);
  return r.row;
};
const decoded = (name: string) => {
  const r = decodeTermRow(rowOf(name));
  if (r === null) throw new Error(`row ${name} did not decode`);
  return r;
};

describe("terms-pause-v1 golden", () => {
  it("is the fixture this test was written for", () => {
    expect(fixture.schema).toBe("terms-pause-v1");
  });
  it("every row decodes", () => {
    for (const { name } of fixture.rows) expect(decodeTermRow(rowOf(name)), name).not.toBeNull();
  });
  it("a live row carries its memory and keep flag", () => {
    const r = decoded("live_with_memory");
    expect(r.memory?.current_bytes).toBe(2147483648);
    expect(r.keep_running).toBe(false);
    expect(r.ended).toBeUndefined();
    expect(canPauseNow(r)).toBe(true);
  });
  it("the warn window and the in-flight pause are told apart", () => {
    expect(decoded("live_kept_in_warn_window").pausing?.phase).toBe("planned");
    expect(decoded("live_kept_in_warn_window").keep_running).toBe(true);
    expect(decoded("pausing_in_flight").pausing?.phase).toBe("pausing");
  });
  it("a paused row survives a reload with its reason and a Resume", () => {
    for (const name of ["paused_memory_survives_reload", "paused_after_reboot_ledger_only"]) {
      const r = decoded(name);
      expect(r.ended?.reason, name).toBe("paused_memory");
      expect(r.ended?.resume.available, name).toBe(true);
      expect(canResume(r), name).toBe(true);
    }
  });
  it("Resume per case: paused and oom_kill yes, a signal with no session id no", () => {
    expect(canResume(decoded("oom_kill_resumable"))).toBe(true);
    expect(decoded("oom_kill_resumable").ended?.reason).toBe("oom_kill");
    const sig = decoded("signal_no_sid_not_resumable");
    expect(sig.ended?.reason).toBe("signal");
    expect(canResume(sig)).toBe(false);
  });
  it("a terminal a restart of the machine took keeps its label and pin and can be resumed", () => {
    const r = decoded("host_restart_ledger_only");
    expect(r.ended?.reason).toBe("host_restart");
    expect([r.label, r.pinned]).toEqual(["tests", true]);
    expect(canResume(r)).toBe(true);
  });
  it("a row nothing was recorded for is Ended with no Resume", () => {
    const r = decoded("nothing_recorded_is_unknown");
    expect(r.ended?.reason).toBe("unknown");
    expect(canResume(r)).toBe(false);
  });
  it("a holder that is not answering is neither resumed nor paused", () => {
    const r = decoded("unresponsive_holder");
    expect(r.unresponsive).toBe(true);
    expect(canResume(r)).toBe(false);
    expect(canPauseNow(r)).toBe(false);
  });
  it("the memory page decodes with its unreadable readings intact", () => {
    const m = decodeTermMemory(fixture.memory.body);
    expect(m?.state).toBe("tight");
    expect(m?.mem_total_bytes).toBe(67108864000);
    expect(m?.candidates.map((c) => c.veto)).toEqual([null, "background_running"]);
    expect(m?.last_acts[0]?.kind).toBe("pause");
    const unread = decodeTermMemory({ ...(fixture.memory.body as object), psi_full_avg10: null, swap_pct: null, mem_available_bytes: null, mem_total_bytes: null });
    expect(unread?.psi_full_avg10).toBeNull();
    expect(unread?.swap_pct).toBeNull();
  });
  it("the load of the machine decodes as the daemon sends it, and is absent from an older one", () => {
    expect(decodeTermMemory(fixture.memory.body)?.load).toBeUndefined();
    const { load } = fixture.memory_with_load;
    expect(decodeTermMemory({ ...(fixture.memory.body as object), load })?.load).toEqual(load);
    // One entry this build cannot name is dropped alone; a verdict that is no boolean is none.
    const odd = decodeTermMemory({ state: "calm", load: { io_busy: "yes", terms: [{ cpu_cores: 1 }, { id: "a", cpu_cores: "x" }], others: [{ kind: "vm" }] } });
    expect(odd?.load?.io_busy).toBe(false);
    expect(odd?.load?.terms).toEqual([{ id: "a", cpu_cores: null, read_bps: null, write_bps: null, io_full_avg10: null }]);
    expect(odd?.load?.others).toEqual([]);
  });
  it("every problem body maps to a typed error", () => {
    for (const rep of fixture.replies) {
      if (rep.problem === undefined) continue;
      const e = resumeErrorFrom(rep.status, rep.problem, "Conflict");
      expect(e.message, rep.name).toBe(rep.problem.detail);
      if (rep.name === "resume_unavailable") {
        expect(e.kind).toBe("unavailable");
        expect(e.reason).toBe("no_sid");
      }
      if (rep.name === "resume_cwd_missing") expect(e.kind).toBe("cwd_missing");
      if (rep.name === "runner_too_old") expect(e.kind).toBe("runner_too_old");
    }
    expect(fixture.replies.find((x) => x.name === "pause_needs_confirm")?.problem?.type).toBe(CONFIRM_WORKING_TYPE);
  });
  it("every reason word the daemon names is one the SPA knows", () => {
    for (const w of fixture.problem_reason_words["resume-unavailable"] ?? []) {
      expect(resumeErrorFrom(409, { type: "urn:kb:errors:resume-unavailable", reason: w }, "x").reason).toBe(w);
    }
  });
});
