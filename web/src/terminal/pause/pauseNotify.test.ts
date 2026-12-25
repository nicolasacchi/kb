import { describe, expect, it } from "vitest";
import type { TermMemoryView } from "../../api/generated/TermMemoryView";
import {
  INITIAL_MEM_NOTE_STATE,
  WOULD_PAUSE_GAP_SECS,
  clipName,
  derivePauseNotes,
  foldPauseNotes,
  memNoteText,
  nextMemoryNotes,
  pauseNoteText,
  type PauseSnap,
} from "./pauseNotify";

const GB = 1024 ** 3;
const snap = (id: string, o: Partial<PauseSnap> = {}): PauseSnap => ({
  id,
  kind: null,
  by: null,
  name: id,
  freedBytes: undefined,
  usedBytes: undefined,
  ...o,
});
const mem = (o: Partial<TermMemoryView> = {}): TermMemoryView => ({
  mode: "dry_run",
  notify: true,
  state: "calm",
  brake: false,
  nothing_idle: false,
  psi_full_avg10: 0,
  swap_pct: 0,
  mem_available_bytes: GB,
  mem_total_bytes: 4 * GB,
  sessions: 1,
  candidates: [],
  last_acts: [],
  would_pause_7d: 0,
  ...o,
});

describe("derivePauseNotes", () => {
  it("the first snapshot is a baseline, never an event", () => {
    expect(derivePauseNotes(null, [snap("a", { kind: "paused", by: "policy" })])).toEqual([]);
  });
  it("a live row that turns paused by policy is one note", () => {
    const n = derivePauseNotes([snap("a")], [snap("a", { kind: "paused", by: "policy", name: "audit", freedBytes: 4.5 * GB })]);
    expect(n).toEqual([{ kind: "paused", id: "a", name: "audit", freedBytes: 4.5 * GB }]);
    expect(pauseNoteText(n[0])).toBe("Paused to free memory: audit · freed 4.5 GB");
  });
  it("a manual pause says nothing", () => {
    expect(derivePauseNotes([snap("a")], [snap("a", { kind: "paused", by: "operator" })])).toEqual([]);
  });
  it("a row that was already ended, or appears ended, is not news", () => {
    expect(derivePauseNotes([snap("a", { kind: "paused", by: "policy" })], [snap("a", { kind: "paused", by: "policy" })])).toEqual([]);
    expect(derivePauseNotes([], [snap("z", { kind: "paused", by: "policy" })])).toEqual([]);
  });
  it("a kill is its own note", () => {
    const n = derivePauseNotes([snap("a")], [snap("a", { kind: "killed", by: "host", name: "audit", usedBytes: 6.1 * GB })]);
    expect(pauseNoteText(n[0])).toBe("Stopped by the out-of-memory killer: audit (6.1 GB)");
  });
});

describe("foldPauseNotes", () => {
  it("two or more pauses become one line; kills are never folded", () => {
    const folded = foldPauseNotes([
      { kind: "paused", id: "a", name: "a", freedBytes: 1 },
      { kind: "killed", id: "k", name: "k", usedBytes: 1 },
      { kind: "paused", id: "b", name: "b", freedBytes: 1 },
      { kind: "paused", id: "c", name: "c", freedBytes: 1 },
    ]);
    expect(folded.map((n) => n.kind)).toEqual(["killed", "paused_many"]);
    expect(pauseNoteText(folded[1])).toBe("3 idle sessions paused to free memory");
  });
  it("a single pause stays named", () => {
    expect(foldPauseNotes([{ kind: "paused", id: "a", name: "a", freedBytes: 1 }])).toHaveLength(1);
  });
});

describe("clipName", () => {
  it("clips long names to one short line and keeps short ones", () => {
    expect(clipName("short")).toBe("short");
    const c = clipName("x".repeat(200));
    expect(Array.from(c)).toHaveLength(60);
    expect(c.endsWith("…")).toBe(true);
  });
});

describe("nextMemoryNotes", () => {
  it("the first read is a baseline", () => {
    const r = nextMemoryNotes(INITIAL_MEM_NOTE_STATE, mem({ state: "tight", nothing_idle: true }), 1000);
    expect(r.notes).toEqual([]);
    expect(r.state.baselined).toBe(true);
  });
  it("nothing-idle is said once per tight episode and again after calm", () => {
    let st = nextMemoryNotes(INITIAL_MEM_NOTE_STATE, mem(), 1000).state;
    const tight = mem({ state: "tight", nothing_idle: true });
    let r = nextMemoryNotes(st, tight, 1010);
    expect(r.notes).toEqual([{ kind: "nothing_idle" }]);
    st = r.state;
    r = nextMemoryNotes(st, tight, 1020);
    expect(r.notes).toEqual([]);
    st = nextMemoryNotes(r.state, mem(), 1030).state;
    r = nextMemoryNotes(st, tight, 1040);
    expect(r.notes).toHaveLength(1);
    expect(memNoteText(r.notes[0], "")).toBe("Memory is tight and nothing idle can be paused.");
  });
  it("dry-run says Would pause at most once per ten minutes", () => {
    let st = nextMemoryNotes(INITIAL_MEM_NOTE_STATE, mem(), 1000).state;
    const act = (at: number) => mem({ last_acts: [{ at_unix: at, term: "a", kind: "would_pause", by: "policy", idle_secs: null, freed_bytes_est: null }], candidates: [{ id: "a", harness: "claude", idle_secs: 2820, anon_bytes: 3.1 * GB, eligible: true, veto: null }] });
    let r = nextMemoryNotes(st, act(1100), 1100);
    expect(r.notes).toHaveLength(1);
    expect(memNoteText(r.notes[0], "kb/lane-3")).toBe("Would pause: kb/lane-3 (idle 47 min, 3.1 GB)");
    st = r.state;
    r = nextMemoryNotes(st, act(1200), 1200);
    expect(r.notes).toEqual([]);
    r = nextMemoryNotes(r.state, act(1300 + WOULD_PAUSE_GAP_SECS), 1300 + WOULD_PAUSE_GAP_SECS);
    expect(r.notes).toHaveLength(1);
  });
  it("outside dry-run there is no Would pause", () => {
    const st = nextMemoryNotes(INITIAL_MEM_NOTE_STATE, mem({ mode: "on" }), 1000).state;
    const r = nextMemoryNotes(st, mem({ mode: "on", last_acts: [{ at_unix: 1100, term: "a", kind: "would_pause", by: "policy", idle_secs: null, freed_bytes_est: null }] }), 1100);
    expect(r.notes).toEqual([]);
  });
});
