import { afterEach, describe, expect, it, vi } from "vitest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { resolveTitle } from "./autoName";
import {
  LABELS_KEY,
  MAX_LABEL_CHARS,
  MAX_PREFS,
  NAMES_KEY,
  PINS_KEY,
  PREFS_EVENT,
  loadPrefs,
  loadTermFacts,
  prunePrefs,
  cleanLabel,
  rememberFacts,
  rememberNames,
  rememberOscTitle,
  __resetOscMemo,
  setLabel,
  togglePin,
  type StorageLike,
} from "./termPrefs";

function mem(init: Record<string, string> = {}): StorageLike & {
  data: Map<string, string>;
  reads: number;
  writes: number;
} {
  const data = new Map(Object.entries(init));
  const s = {
    data,
    reads: 0,
    writes: 0,
    getItem: (k: string) => {
      s.reads++;
      return data.get(k) ?? null;
    },
    setItem: (k: string, v: string) => {
      s.writes++;
      data.set(k, v);
    },
    removeItem: (k: string) => {
      s.writes++;
      data.delete(k);
    },
  };
  return s;
}

const throwing: StorageLike = {
  getItem: () => {
    throw new Error("denied");
  },
  setItem: () => {
    throw new Error("quota");
  },
  removeItem: () => {
    throw new Error("denied");
  },
};

describe("labels", () => {
  it("sets, replaces and clears", () => {
    const s = mem();
    setLabel("a", "hello", s);
    expect(loadPrefs(s).labels).toEqual({ a: "hello" });
    setLabel("a", "world", s);
    expect(loadPrefs(s).labels).toEqual({ a: "world" });
    setLabel("a", null, s);
    expect(loadPrefs(s).labels).toEqual({});
    setLabel("a", "x", s);
    setLabel("a", "   ", s);
    expect(loadPrefs(s).labels).toEqual({});
  });
  it("trims, strips control characters and caps", () => {
    const s = mem();
    setLabel("a", "  hi\u0000 there\n\u009f  ", s);
    expect(loadPrefs(s).labels.a).toBe("hi there");
    setLabel("b", "é".repeat(100), s);
    expect(Array.from(loadPrefs(s).labels.b).length).toBe(MAX_LABEL_CHARS);
    setLabel("c", "😀".repeat(100), s);
    expect(Array.from(loadPrefs(s).labels.c).length).toBe(MAX_LABEL_CHARS);
  });
  it("rejects ids outside the grammar", () => {
    const s = mem();
    for (const id of ["", "A", "-a", "a b", "a/b", "x".repeat(33), "__proto__"]) setLabel(id, "x", s);
    expect(s.writes).toBe(0);
    expect(loadPrefs(s).labels).toEqual({});
  });
  it("evicts the oldest-inserted past MAX_PREFS, even for integer-like ids", () => {
    const s = mem();
    for (let i = 0; i < MAX_PREFS + 5; i++) setLabel(`${i + 10}`, `l${i}`, s);
    const l = loadPrefs(s).labels;
    expect(Object.keys(l).length).toBe(MAX_PREFS);
    expect(l["10"]).toBeUndefined();
    expect(l["14"]).toBeUndefined();
    expect(l["15"]).toBe("l5");
    expect(l[`${MAX_PREFS + 14}`]).toBe(`l${MAX_PREFS + 4}`);
  });
});

describe("pins", () => {
  it("toggle returns the new state", () => {
    const s = mem();
    expect(togglePin("a", s)).toBe(true);
    expect(loadPrefs(s).pins.has("a")).toBe(true);
    expect(togglePin("a", s)).toBe(false);
    expect(loadPrefs(s).pins.size).toBe(0);
    expect(togglePin("Bad Id", s)).toBe(false);
  });
  it("evicts the oldest past MAX_PREFS", () => {
    const s = mem();
    for (let i = 0; i < MAX_PREFS + 3; i++) togglePin(`p${i}`, s);
    const p = loadPrefs(s).pins;
    expect(p.size).toBe(MAX_PREFS);
    expect(p.has("p0")).toBe(false);
    expect(p.has("p3")).toBe(true);
  });
});

describe("prunePrefs", () => {
  it("removes stale ids, keeps live ones", () => {
    const s = mem();
    setLabel("a", "A", s);
    setLabel("b", "B", s);
    togglePin("a", s);
    togglePin("c", s);
    prunePrefs(["a"], s);
    const p = loadPrefs(s);
    expect(p.labels).toEqual({ a: "A" });
    expect([...p.pins]).toEqual(["a"]);
    prunePrefs([], s);
    expect(s.data.has(LABELS_KEY)).toBe(false);
    expect(s.data.has(PINS_KEY)).toBe(false);
  });
  it("does not write when nothing changed", () => {
    const s = mem();
    setLabel("a", "A", s);
    togglePin("a", s);
    const before = s.writes;
    prunePrefs(["a", "zzz"], s);
    expect(s.writes).toBe(before);
  });
  it("is literal: an empty list clears everything", () => {
    const s = mem();
    setLabel("a", "A", s);
    prunePrefs([], s);
    expect(loadPrefs(s).labels).toEqual({});
  });
});

describe("corruption and failure", () => {
  const bad = ["", "{", "null", "42", '"s"', '{"a":"b"}', "[1,2]", '[["a"]]', '[["A","x"]]', '[["a",5]]'];
  it("loadPrefs degrades every malformed value to empty", () => {
    for (const v of bad) {
      const s = mem({ [LABELS_KEY]: v, [PINS_KEY]: v });
      const p = loadPrefs(s);
      expect(p.labels).toEqual({});
      expect(p.pins.size).toBe(0);
    }
  });
  it("keeps valid entries around invalid ones", () => {
    const s = mem({ [LABELS_KEY]: '[["a","ok"],["B","no"],7,["c",""]]', [PINS_KEY]: '["a",3,"X","a"]' });
    const p = loadPrefs(s);
    expect(p.labels).toEqual({ a: "ok" });
    expect([...p.pins]).toEqual(["a"]);
  });
  it("overwrites a corrupt store on the next write", () => {
    const s = mem({ [LABELS_KEY]: "{" });
    setLabel("a", "x", s);
    expect(loadPrefs(s).labels).toEqual({ a: "x" });
  });
  it("throwing storage never throws", () => {
    expect(loadPrefs(throwing)).toEqual({ labels: {}, pins: new Set(), names: {} });
    expect(() => setLabel("a", "x", throwing)).not.toThrow();
    expect(() => togglePin("a", throwing)).not.toThrow();
    expect(() => rememberOscTitle("a", "x", "sess-1", throwing)).not.toThrow();
    expect(() => rememberNames([{ id: "a", title: "x", source: "native" }], throwing)).not.toThrow();
    expect(() => prunePrefs([], throwing)).not.toThrow();
  });
  it("no storage at all is empty prefs", () => {
    expect(loadPrefs(null)).toEqual({ labels: {}, pins: new Set(), names: {} });
    expect(() => setLabel("a", "x", null)).not.toThrow();
    expect(() => rememberOscTitle("a", "x", null, null)).not.toThrow();
    expect(() => rememberNames([{ id: "a", title: "x", source: "native" }], null)).not.toThrow();
  });
});

describe("remembered names", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("remembers rows named by the native, osc and derived rungs only", () => {
    const s = mem();
    vi.spyOn(Date, "now").mockReturnValue(1000);
    rememberNames(
      [
        { id: "a", title: "refactor auth", source: "native" },
        { id: "b", title: "Wire the rail", source: "osc" },
        { id: "c", title: "first prompt", source: "derived" },
        { id: "d", title: "mine", source: "label" },
        { id: "e", title: "old name", source: "memory" },
        { id: "f", title: "starting…", source: "fallback" },
      ],
      s,
    );
    expect(loadPrefs(s).names).toEqual({
      a: { name: "refactor auth", source: "native", at: 1000 },
      b: { name: "Wire the rail", source: "osc", at: 1000 },
      c: { name: "first prompt", source: "derived", at: 1000 },
    });
    expect(s.writes).toBe(1);
  });

  it("stamps a name with the session the row is bound to", () => {
    const s = mem();
    vi.spyOn(Date, "now").mockReturnValue(1000);
    rememberNames(
      [
        { id: "a", title: "one", source: "derived", sid: "sess-1" },
        { id: "b", title: "two", source: "osc", sid: null },
        { id: "c", title: "three", source: "native", sid: "not a sid!" },
      ],
      s,
    );
    expect(loadPrefs(s).names).toEqual({
      a: { name: "one", source: "derived", sid: "sess-1", at: 1000 },
      b: { name: "two", source: "osc", at: 1000 },
      c: { name: "three", source: "native", at: 1000 },
    });
  });

  it("the same name under another session is a change; under the same one it is not", () => {
    const s = mem();
    rememberNames([{ id: "a", title: "one", source: "derived", sid: "sess-1" }], s);
    const before = s.writes;
    rememberNames([{ id: "a", title: "one", source: "derived", sid: "sess-1" }], s);
    expect(s.writes).toBe(before);
    rememberNames([{ id: "a", title: "one", source: "derived", sid: "sess-2" }], s);
    expect(s.writes).toBe(before + 1);
    expect(loadPrefs(s).names.a.sid).toBe("sess-2");
    // The row is no longer bound: the stamp goes with it.
    rememberNames([{ id: "a", title: "one", source: "osc" }], s);
    expect(loadPrefs(s).names.a).not.toHaveProperty("sid");
  });

  it("a program title written later keeps the name's session", () => {
    const s = mem();
    rememberNames([{ id: "a", title: "one", source: "derived", sid: "sess-1" }], s);
    rememberOscTitle("a", "Wire the rail", "sess-2", s);
    expect(loadPrefs(s).names.a).toMatchObject({ name: "one", sid: "sess-1", osc: "Wire the rail", oscSid: "sess-2" });
  });

  it("does not touch storage when no row carries an automatic name", () => {
    const s = mem();
    rememberNames([{ id: "a", title: "mine", source: "label" }], s);
    rememberNames([], s);
    expect(s.writes).toBe(0);
    expect(s.data.has(NAMES_KEY)).toBe(false);
  });

  it("writes nothing when every name is already remembered", () => {
    const s = mem();
    const rows = [
      { id: "a", title: "one", source: "native" as const },
      { id: "b", title: "two", source: "derived" as const },
    ];
    rememberNames(rows, s);
    const before = s.writes;
    rememberNames(rows, s);
    rememberNames([...rows].reverse(), s);
    expect(s.writes).toBe(before);
  });

  it("a row that falls back to its remembered name keeps the entry as it was", () => {
    const s = mem();
    rememberNames([{ id: "a", title: "Fix it", source: "derived" }], s);
    const before = s.writes;
    rememberNames([{ id: "a", title: "Fix it", source: "memory" }], s);
    expect(s.writes).toBe(before);
    expect(loadPrefs(s).names.a).toMatchObject({ name: "Fix it", source: "derived" });
  });

  it("updates a changed name in one write and leaves the others' timestamps alone", () => {
    const s = mem();
    const now = vi.spyOn(Date, "now").mockReturnValue(1000);
    rememberNames(
      [
        { id: "a", title: "one", source: "derived" },
        { id: "b", title: "two", source: "derived" },
      ],
      s,
    );
    now.mockReturnValue(2000);
    const before = s.writes;
    rememberNames(
      [
        { id: "a", title: "one", source: "derived" },
        { id: "b", title: "two, renamed", source: "native" },
      ],
      s,
    );
    expect(s.writes).toBe(before + 1);
    expect(loadPrefs(s).names).toEqual({
      a: { name: "one", source: "derived", at: 1000 },
      b: { name: "two, renamed", source: "native", at: 2000 },
    });
  });

  it("rejects ids outside the grammar and blank names", () => {
    const s = mem();
    rememberNames(
      [
        { id: "Bad Id", title: "x", source: "native" },
        { id: "__proto__", title: "x", source: "native" },
        { id: "a", title: " \u200B ", source: "native" },
      ],
      s,
    );
    rememberOscTitle("Bad Id", "x", null, s);
    expect(s.writes).toBe(0);
    expect(loadPrefs(s).names).toEqual({});
  });

  it("stores names clean: control and invisible characters stripped", () => {
    const s = mem();
    rememberNames([{ id: "a", title: " Fix\u0000 it\u202E\n", source: "native" }], s);
    expect(loadPrefs(s).names.a.name).toBe("Fix it");
  });

  it("evicts the oldest-inserted name past MAX_PREFS, even for integer-like ids", () => {
    const s = mem();
    for (let i = 0; i < MAX_PREFS + 5; i++) rememberNames([{ id: `${i + 10}`, title: `n${i}`, source: "derived" }], s);
    const n = loadPrefs(s).names;
    expect(Object.keys(n).length).toBe(MAX_PREFS);
    expect(n["10"]).toBeUndefined();
    expect(n["14"]).toBeUndefined();
    expect(n["15"].name).toBe("n5");
    expect(n[`${MAX_PREFS + 14}`].name).toBe(`n${MAX_PREFS + 4}`);
  });

  it("renaming an old entry does not make it the newest", () => {
    const s = mem();
    for (let i = 0; i < MAX_PREFS; i++) rememberNames([{ id: `t${i}`, title: `n${i}`, source: "derived" }], s);
    rememberNames([{ id: "t0", title: "renamed", source: "derived" }], s);
    rememberNames([{ id: "fresh", title: "new", source: "derived" }], s);
    const n = loadPrefs(s).names;
    expect(n.t0).toBeUndefined();
    expect(n.t1.name).toBe("n1");
    expect(n.fresh.name).toBe("new");
  });

  it("rows listed together never evict each other, so a repeat call settles", () => {
    const s = mem();
    rememberNames([{ id: "gone", title: "stale", source: "derived" }], s);
    const rows = Array.from({ length: MAX_PREFS + 5 }, (_, i) => ({
      id: `t${i}`,
      title: `n${i}`,
      source: "derived" as const,
    }));
    rememberNames(rows, s);
    const n = loadPrefs(s).names;
    expect(Object.keys(n).length).toBe(MAX_PREFS);
    expect(n.gone).toBeUndefined(); // the entry of a row not listed goes first
    expect(n.t0.name).toBe("n0");
    expect(n[`t${MAX_PREFS - 1}`].name).toBe(`n${MAX_PREFS - 1}`);
    expect(n[`t${MAX_PREFS}`]).toBeUndefined(); // no room left: not stored
    const before = s.writes;
    rememberNames(rows, s);
    expect(s.writes).toBe(before);
  });

  it("prunePrefs drops the names of ids that are gone", () => {
    const s = mem();
    rememberNames(
      [
        { id: "a", title: "one", source: "derived" },
        { id: "b", title: "two", source: "derived" },
      ],
      s,
    );
    rememberOscTitle("c", "three", null, s);
    const before = s.writes;
    prunePrefs(["a", "b", "c", "zzz"], s);
    expect(s.writes).toBe(before);
    prunePrefs(["a"], s);
    expect(Object.keys(loadPrefs(s).names)).toEqual(["a"]);
    prunePrefs([], s);
    expect(s.data.has(NAMES_KEY)).toBe(false);
  });
});

describe("remembered program titles", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("stores the title on the entry's osc, before any name is known", () => {
    const s = mem();
    vi.spyOn(Date, "now").mockReturnValue(1000);
    rememberOscTitle("a", "Wire the rail", null, s);
    expect(loadPrefs(s).names.a).toEqual({ name: "", source: "osc", osc: "Wire the rail", at: 1000 });
  });

  it("stamps the title with the session it was seen under", () => {
    const s = mem();
    rememberOscTitle("a", "Wire the rail", "sess-1", s);
    expect(loadPrefs(s).names.a).toMatchObject({ osc: "Wire the rail", oscSid: "sess-1" });
  });

  it("an unchanged title is never moved to a different session", () => {
    const s = mem();
    rememberOscTitle("a", "Task A", "sess-1", s);
    const before = s.writes;
    rememberOscTitle("a", "Task A", "sess-2", s);
    rememberOscTitle("a", "\u2810 Task A", "sess-2", s); // nor by a spinner frame of it
    expect(s.writes).toBe(before);
    expect(loadPrefs(s).names.a).toMatchObject({ osc: "Task A", oscSid: "sess-1" });
  });

  it("an unchanged title may go from no session to a session, and never back", () => {
    const s = mem();
    rememberOscTitle("a", "Task A", null, s);
    expect(loadPrefs(s).names.a).not.toHaveProperty("oscSid");
    const before = s.writes;
    // The program titled itself before the first beat bound it.
    rememberOscTitle("a", "Task A", "sess-1", s);
    expect(s.writes).toBe(before + 1);
    expect(loadPrefs(s).names.a.oscSid).toBe("sess-1");
    // The binding is unknown again (or malformed): the stamp it earned stays.
    rememberOscTitle("a", "Task A", null, s);
    rememberOscTitle("a", "Task A", "not a sid!", s);
    rememberOscTitle("a", "Task A", undefined, s);
    expect(s.writes).toBe(before + 1);
    expect(loadPrefs(s).names.a.oscSid).toBe("sess-1");
  });

  it("a title that differs is saved under the session it arrived with, known or not", () => {
    const s = mem();
    rememberOscTitle("a", "Task A", "sess-1", s);
    rememberOscTitle("a", "Task B", "sess-2", s);
    expect(loadPrefs(s).names.a).toMatchObject({ osc: "Task B", oscSid: "sess-2" });
    rememberOscTitle("a", "Task C", null, s);
    expect(loadPrefs(s).names.a).toMatchObject({ osc: "Task C" });
    expect(loadPrefs(s).names.a).not.toHaveProperty("oscSid");
  });

  it("a header that remounts after a re-bind cannot name the new session after the old task", () => {
    const s = mem();
    const ctx = { id: "a", label: null, bound: true, paneDead: false, project: "kb", harness: "claude", cwd: "/w/kb" };
    const titleFor = (sid: string, live: { title?: string }) =>
      resolveTitle({
        ...ctx,
        sid,
        live: { session_id: sid, ...live } as unknown as LiveStatusRow,
        remembered: loadPrefs(s).names.a,
      });
    // Session 1 titles the terminal.
    rememberOscTitle("a", "Task A", "sess-1", s);
    expect(titleFor("sess-1", { title: "first prompt" })).toEqual({ title: "Task A", source: "osc" });
    // The terminal re-binds to session 2; the old title is still on the screen. The header
    // remounts (a fresh caller with no memory, and a fresh memo) and reports what it sees.
    __resetOscMemo();
    rememberOscTitle("a", "Task A", "sess-2", s);
    expect(loadPrefs(s).names.a.oscSid).toBe("sess-1");
    expect(titleFor("sess-2", { title: "Review the diff" })).toEqual({ title: "Review the diff", source: "derived" });
    // Session 2 sets its own title: that one is its own.
    rememberOscTitle("a", "Task B", "sess-2", s);
    expect(titleFor("sess-2", { title: "Review the diff" })).toEqual({ title: "Task B", source: "osc" });
  });

  it("a spinner frame is not a change: one write for a whole animation, and storage is not read again", () => {
    const s = mem();
    rememberOscTitle("a", "\u2733 Wire the rail", "sess-1", s);
    expect(loadPrefs(s).names.a.osc).toBe("Wire the rail");
    const { reads, writes } = s;
    for (const frame of ["\u2810", "\u2802", "\u2820", "\u00B7", "\u2733"]) {
      rememberOscTitle("a", `${frame} Wire the rail`, "sess-1", s);
    }
    rememberOscTitle("a", "  Wire\tthe rail\u0007 ", "sess-1", s);
    expect(s.reads).toBe(reads);
    expect(s.writes).toBe(writes);
    rememberOscTitle("a", "\u2810 Review the diff", "sess-1", s);
    expect(s.writes).toBe(writes + 1);
    expect(loadPrefs(s).names.a.osc).toBe("Review the diff");
  });

  it("a title storage already holds is not written again by a fresh memo", () => {
    const s = mem();
    rememberOscTitle("a", "Wire the rail", "sess-1", s);
    const before = s.writes;
    __resetOscMemo();
    rememberOscTitle("a", "\u2810 Wire the rail", "sess-1", s);
    expect(s.writes).toBe(before);
  });

  it("stores the same title again once its entry is gone from storage", () => {
    const s = mem();
    rememberOscTitle("a", "Wire the rail", null, s);
    prunePrefs([], s);
    expect(loadPrefs(s).names.a).toBeUndefined();
    rememberOscTitle("a", "Wire the rail", null, s);
    expect(loadPrefs(s).names.a.osc).toBe("Wire the rail");

    // Pushed out by a full list of rows that does not include it.
    const rows = Array.from({ length: MAX_PREFS }, (_, i) => ({
      id: `t${i}`,
      title: `n${i}`,
      source: "derived" as const,
    }));
    rememberNames(rows, s);
    expect(loadPrefs(s).names.a).toBeUndefined();
    rememberOscTitle("a", "Wire the rail", null, s);
    expect(loadPrefs(s).names.a.osc).toBe("Wire the rail");
  });

  it("caps the title at 120 characters", () => {
    const s = mem();
    rememberOscTitle("a", "\u{1F600}".repeat(300), null, s);
    expect(Array.from(loadPrefs(s).names.a.osc ?? "").length).toBe(120);
  });

  it("a name learned later keeps the title and its session, and a new title keeps the name", () => {
    const s = mem();
    rememberOscTitle("a", "Wire the rail", "sess-1", s);
    rememberNames([{ id: "a", title: "Wire the rail", source: "osc" }], s);
    expect(loadPrefs(s).names.a).toMatchObject({
      name: "Wire the rail",
      source: "osc",
      osc: "Wire the rail",
      oscSid: "sess-1",
    });
    rememberOscTitle("a", "Review the diff", "sess-1", s);
    expect(loadPrefs(s).names.a).toMatchObject({
      name: "Wire the rail",
      source: "osc",
      osc: "Review the diff",
      oscSid: "sess-1",
    });
  });

  it("a title that is empty or only a status glyph is ignored: the last real one stays", () => {
    const s = mem();
    rememberOscTitle("a", "Wire the rail", null, s);
    const before = s.writes;
    rememberOscTitle("a", "", null, s);
    rememberOscTitle("a", " \u2810 ", null, s);
    rememberOscTitle("never-seen", "", null, s);
    expect(s.writes).toBe(before);
    const n = loadPrefs(s).names;
    expect(n.a.osc).toBe("Wire the rail");
    expect(n["never-seen"]).toBeUndefined();
  });

  it("past MAX_PREFS the entry written longest ago goes, not the oldest-inserted", () => {
    const s = mem();
    const now = vi.spyOn(Date, "now");
    for (let i = 0; i < MAX_PREFS; i++) {
      now.mockReturnValue(1000 + i);
      rememberOscTitle(`t${i}`, `title ${i}`, null, s);
    }
    // t0 was inserted first, but its terminal is alive: it has just changed its title.
    now.mockReturnValue(5000);
    rememberOscTitle("t0", "fresh title", null, s);
    // t1's terminal has just had its name learned.
    now.mockReturnValue(5500);
    rememberNames([{ id: "t1", title: "a name", source: "derived" }], s);
    now.mockReturnValue(6000);
    rememberOscTitle("extra", "one more", null, s);
    const n = loadPrefs(s).names;
    expect(Object.keys(n).length).toBe(MAX_PREFS);
    expect(n.t0.osc).toBe("fresh title");
    expect(n.t1.name).toBe("a name");
    expect(n.t2).toBeUndefined();
    expect(n.t3.osc).toBe("title 3");
    expect(n.extra.osc).toBe("one more");
  });

  it("never evicts the entry it is writing, even when the clock ran backwards", () => {
    const s = mem();
    const now = vi.spyOn(Date, "now").mockReturnValue(9000);
    for (let i = 0; i < MAX_PREFS; i++) rememberOscTitle(`t${i}`, `title ${i}`, null, s);
    now.mockReturnValue(1);
    rememberOscTitle("extra", "one more", null, s);
    const n = loadPrefs(s).names;
    expect(Object.keys(n).length).toBe(MAX_PREFS);
    expect(n.extra.osc).toBe("one more");
    expect(n.t0).toBeUndefined();
  });
});

describe("remembered facts", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });
  const fact = (id: string, cwd = `/w/${id}`, harness = "claude", started = 100) => ({ id, cwd, harness, started });
  const none = (id: string) => ({ id, cwd: "", harness: "", started: 0 });

  it("keeps the last label, pin and title a runner reported, cleaned on the way back", () => {
    const s = mem();
    const reported = { label: "release", pinned: true, title: "Fix login", titleSid: "s-1" };
    rememberFacts([{ ...fact("a"), ...reported }], s);
    expect(loadTermFacts(s).get("a")).toEqual({ cwd: "/w/a", harness: "claude", started: 100, ...reported });
    const { writes } = s;
    rememberFacts([{ ...fact("a"), ...reported }], s);
    expect(s.writes).toBe(writes);
    // A cleared label is known to be none; a row that does not say keeps the stored one.
    rememberFacts([{ ...fact("a"), ...reported, label: null }], s);
    rememberFacts([{ ...fact("a"), title: "Fix login", titleSid: "s-1" }], s);
    expect(loadTermFacts(s).get("a")).toMatchObject({ label: null, pinned: true });
    const bad = { cwd: "/w/a", harness: "claude", started: 1, label: 7, pinned: "yes", title: "\u0007", titleSid: "s-1" };
    const corrupt = mem({ [NAMES_KEY]: JSON.stringify([["a", { name: "", source: "osc", at: 1, facts: bad }]]) });
    expect(loadTermFacts(corrupt).get("a")).toEqual({ cwd: "/w/a", harness: "claude", started: 1 });
  });

  it("stores the facts of every listed terminal in one write, beside nothing else", () => {
    const s = mem();
    vi.spyOn(Date, "now").mockReturnValue(1000);
    rememberFacts([fact("a"), fact("b", "/srv/app", "codex", 200)], s);
    expect(s.writes).toBe(1);
    expect(Object.fromEntries(loadTermFacts(s))).toEqual({
      a: { cwd: "/w/a", harness: "claude", started: 100 },
      b: { cwd: "/srv/app", harness: "codex", started: 200 },
    });
    // The entry carries no name: it never names a row.
    expect(loadPrefs(s).names.a).toEqual({ name: "", source: "derived", facts: { cwd: "/w/a", harness: "claude", started: 100 }, at: 1000 });
  });

  it("writes nothing when nothing changed, and nothing for a list that knows nothing", () => {
    const s = mem();
    rememberFacts([fact("a"), fact("b")], s);
    const before = s.writes;
    rememberFacts([fact("a"), fact("b")], s);
    rememberFacts([fact("b"), fact("a")], s);
    expect(s.writes).toBe(before);
    const empty = mem();
    rememberFacts([none("a")], empty);
    rememberFacts([], empty);
    expect(empty.writes).toBe(0);
  });

  it("a fact the row does not carry now keeps the stored one; a new one replaces it", () => {
    const s = mem();
    rememberFacts([fact("a")], s);
    const before = s.writes;
    rememberFacts([none("a")], s); // the terminal stopped answering
    expect(s.writes).toBe(before);
    rememberFacts([{ id: "a", cwd: "/w/moved", harness: "", started: 0 }], s);
    expect(loadTermFacts(s).get("a")).toEqual({ cwd: "/w/moved", harness: "claude", started: 100 });
    expect(s.writes).toBe(before + 1);
  });

  it("remembers the bound session exactly: given it is taken as it is, absent it is kept", () => {
    const s = mem();
    rememberFacts([{ ...fact("a"), sid: "sess-1" }], s);
    expect(loadTermFacts(s).get("a")).toEqual({ cwd: "/w/a", harness: "claude", started: 100, sid: "sess-1" });
    const before = s.writes;
    // The terminal stopped answering: nothing is known now, the session included.
    rememberFacts([none("a")], s);
    rememberFacts([fact("a")], s);
    expect(s.writes).toBe(before);
    expect(loadTermFacts(s).get("a")?.sid).toBe("sess-1");
    // It answers and is bound to another session; then to none (a malformed id is none).
    rememberFacts([{ ...fact("a"), sid: "sess-2" }], s);
    expect(loadTermFacts(s).get("a")?.sid).toBe("sess-2");
    rememberFacts([{ ...fact("a"), sid: "" }], s);
    expect(loadTermFacts(s).get("a")).toEqual({ cwd: "/w/a", harness: "claude", started: 100 });
    rememberFacts([{ ...fact("a"), sid: "not a sid!" }], s);
    expect(loadTermFacts(s).get("a")).not.toHaveProperty("sid");
    expect(s.writes).toBe(before + 2);
  });

  it("forgets the facts of an id that left the list, and keeps that entry's name", () => {
    const s = mem();
    rememberFacts([fact("a"), fact("b"), fact("c")], s);
    rememberNames([{ id: "b", title: "Fix login", source: "derived", sid: "sess-1" }], s);
    rememberOscTitle("c", "Wire the rail", null, s);
    rememberFacts([fact("a")], s);
    expect([...loadTermFacts(s).keys()]).toEqual(["a"]);
    const n = loadPrefs(s).names;
    expect(n.b).toMatchObject({ name: "Fix login", sid: "sess-1" });
    expect(n.b).not.toHaveProperty("facts");
    expect(n.c).toMatchObject({ osc: "Wire the rail" });
    rememberFacts([], s);
    expect(loadTermFacts(s).size).toBe(0);
    expect(Object.keys(loadPrefs(s).names).sort()).toEqual(["b", "c"]);
  });

  it("a name or a program title learned later keeps the facts, and the facts keep them", () => {
    const s = mem();
    rememberFacts([fact("a")], s);
    rememberNames([{ id: "a", title: "Fix login", source: "derived", sid: "sess-1" }], s);
    rememberOscTitle("a", "Wire the rail", "sess-1", s);
    rememberFacts([fact("a", "/w/moved")], s);
    expect(loadPrefs(s).names.a).toMatchObject({
      name: "Fix login",
      sid: "sess-1",
      osc: "Wire the rail",
      oscSid: "sess-1",
      facts: { cwd: "/w/moved", harness: "claude", started: 100 },
    });
  });

  it("prunePrefs drops them with the rest of a gone id", () => {
    const s = mem();
    rememberFacts([fact("a"), fact("b")], s);
    prunePrefs(["a"], s);
    expect([...loadTermFacts(s).keys()]).toEqual(["a"]);
  });

  it("keeps a cwd byte for byte or not at all, and rejects ids outside the grammar", () => {
    const s = mem();
    rememberFacts(
      [
        fact("a", "/w/my project "),
        fact("b", "/w/bad\u0000cwd"),
        fact("c", "/" + "x".repeat(2000)),
        fact("Bad Id"),
        { id: "d", cwd: "/w/d", harness: " codex\n", started: Number.NaN },
      ],
      s,
    );
    expect(Object.fromEntries(loadTermFacts(s))).toEqual({
      a: { cwd: "/w/my project ", harness: "claude", started: 100 },
      b: { cwd: "", harness: "claude", started: 100 },
      c: { cwd: "", harness: "claude", started: 100 },
      d: { cwd: "/w/d", harness: "codex", started: 0 },
    });
  });

  it("is bounded like the names: entries of ids not listed go first, listed ones never evict each other", () => {
    const s = mem();
    for (let i = 0; i < 10; i++) rememberNames([{ id: `old${i}`, title: `n${i}`, source: "derived" }], s);
    const rows = Array.from({ length: MAX_PREFS + 5 }, (_, i) => fact(`t${i}`));
    rememberFacts(rows, s);
    expect(Object.keys(loadPrefs(s).names).length).toBe(MAX_PREFS);
    expect(loadTermFacts(s).size).toBe(MAX_PREFS);
    expect(loadTermFacts(s).has("t0")).toBe(true);
    expect(loadTermFacts(s).has(`t${MAX_PREFS}`)).toBe(false);
    const before = s.writes;
    rememberFacts(rows, s);
    expect(s.writes).toBe(before);
  });

  it("degrades malformed stored facts to none, keeping the rest of the entry", () => {
    const e = { name: "n", source: "derived", at: 1 };
    const s = mem({
      [NAMES_KEY]: JSON.stringify([
        ["a", { ...e, facts: 7 }],
        ["b", { ...e, facts: { cwd: 5, harness: null, started: "1" } }],
        ["c", { ...e, facts: { cwd: "/w/c", harness: 3, started: -4 } }],
        ["d", { name: "", source: "derived", facts: { cwd: "", harness: "", started: 0 }, at: 1 }],
        ["e", { name: "", source: "derived", facts: { cwd: "/w/e", harness: "omp", started: 9 }, at: 1 }],
      ]),
    });
    expect(loadPrefs(s).names).toEqual({
      a: e,
      b: e,
      c: { ...e, facts: { cwd: "/w/c", harness: "", started: 0 } },
      e: { name: "", source: "derived", facts: { cwd: "/w/e", harness: "omp", started: 9 }, at: 1 },
    });
  });

  it("refusing or absent storage never throws", () => {
    expect(() => rememberFacts([fact("a")], throwing)).not.toThrow();
    expect(() => rememberFacts([fact("a")], null)).not.toThrow();
    expect(loadTermFacts(throwing).size).toBe(0);
    expect(loadTermFacts(null).size).toBe(0);
  });
});

describe("names: corruption", () => {
  const ok = { name: "n", source: "derived", at: 1 };
  it("degrades every malformed value to no names", () => {
    const bad = [
      "",
      "{",
      "null",
      "42",
      '"s"',
      '{"a":{"name":"n","source":"derived","at":1}}',
      "[1,2]",
      '[["a"]]',
      '[["a","n"]]',
      '[["a",null]]',
      '[["a",[]]]',
      JSON.stringify([["A", ok]]),
      JSON.stringify([["a", { ...ok, name: 5 }]]),
      JSON.stringify([["a", { ...ok, source: "label" }]]),
      JSON.stringify([["a", { ...ok, source: "memory" }]]),
      JSON.stringify([["a", { ...ok, at: "1" }]]),
      JSON.stringify([["a", { ...ok, at: null }]]),
      JSON.stringify([["a", { ...ok, name: "\u200B" }]]),
    ];
    for (const v of bad) expect(loadPrefs(mem({ [NAMES_KEY]: v })).names).toEqual({});
  });

  it("keeps valid entries around invalid ones, first entry of a duplicate id wins", () => {
    const s = mem({
      [NAMES_KEY]: JSON.stringify([
        ["a", { ...ok, osc: 7, extra: true }],
        ["B", ok],
        7,
        ["a", { ...ok, name: "dup" }],
        ["c", { name: "", source: "osc", osc: " title\u0000 ", at: 2 }],
      ]),
    });
    expect(loadPrefs(s).names).toEqual({
      a: { name: "n", source: "derived", at: 1 },
      c: { name: "", source: "osc", osc: "title", at: 2 },
    });
  });

  it("keeps a session stamp only when it is well-formed and there is a title to stamp", () => {
    const s = mem({
      [NAMES_KEY]: JSON.stringify([
        ["a", { ...ok, osc: "t", oscSid: "sess-1" }],
        ["b", { ...ok, osc: "t", oscSid: "not a sid!" }],
        ["c", { ...ok, osc: "t", oscSid: 7 }],
        ["d", { ...ok, oscSid: "sess-1" }],
      ]),
    });
    expect(loadPrefs(s).names).toEqual({
      a: { ...ok, osc: "t", oscSid: "sess-1" },
      b: { ...ok, osc: "t" },
      c: { ...ok, osc: "t" },
      d: ok,
    });
  });

  it("keeps a name's session only when it is well-formed and there is a name to stamp", () => {
    const s = mem({
      [NAMES_KEY]: JSON.stringify([
        ["a", { ...ok, sid: "sess-1" }],
        ["b", { ...ok, sid: "not a sid!" }],
        ["c", { ...ok, sid: 7 }],
        ["d", { name: "", source: "osc", osc: "t", sid: "sess-1", at: 1 }],
        ["e", ok], // written before names were stamped: still read
      ]),
    });
    expect(loadPrefs(s).names).toEqual({
      a: { ...ok, sid: "sess-1" },
      b: ok,
      c: ok,
      d: { name: "", source: "osc", osc: "t", at: 1 },
      e: ok,
    });
  });

  it("a corrupt names store does not disturb labels and pins, and is overwritten by the next write", () => {
    const s = mem({ [NAMES_KEY]: "{" });
    setLabel("a", "A", s);
    togglePin("a", s);
    expect(loadPrefs(s)).toEqual({ labels: { a: "A" }, pins: new Set(["a"]), names: {} });
    rememberNames([{ id: "a", title: "one", source: "native" }], s);
    expect(loadPrefs(s).names.a.name).toBe("one");
  });
});

describe("PREFS_EVENT", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  function listen(): string[] {
    const seen: string[] = [];
    vi.stubGlobal("window", { dispatchEvent: (e: Event) => seen.push(e.type) > 0 });
    return seen;
  }

  it("is raised once per successful write of labels, pins or names", () => {
    const seen = listen();
    const s = mem();
    setLabel("a", "A", s);
    expect(seen).toEqual([PREFS_EVENT]);
    togglePin("a", s);
    expect(seen.length).toBe(2);
    rememberOscTitle("a", "title", null, s);
    expect(seen.length).toBe(3);
    rememberNames(
      [
        { id: "a", title: "one", source: "native" },
        { id: "b", title: "two", source: "native" },
      ],
      s,
    );
    expect(seen.length).toBe(4);
    prunePrefs([], s);
    expect(seen.length).toBe(7);
    expect(new Set(seen)).toEqual(new Set([PREFS_EVENT]));
  });

  it("is raised by a facts write only when a fact changed", () => {
    const s = mem();
    const seen = listen();
    const rows = [{ id: "a", cwd: "/w/a", harness: "claude", started: 1 }];
    rememberFacts(rows, s);
    expect(seen).toEqual([PREFS_EVENT]);
    rememberFacts(rows, s);
    rememberFacts([{ id: "a", cwd: "", harness: "", started: 0 }], s);
    expect(seen.length).toBe(1);
    rememberFacts([], s);
    expect(seen.length).toBe(2);
  });

  it("is not raised when nothing was written", () => {
    const s = mem();
    rememberNames([{ id: "a", title: "one", source: "native" }], s);
    rememberOscTitle("a", "title", null, s);
    const seen = listen();
    rememberNames([{ id: "a", title: "one", source: "native" }], s);
    rememberOscTitle("a", "\u2810 title", null, s);
    __resetOscMemo();
    rememberOscTitle("a", "\u2810 title", null, s);
    prunePrefs(["a"], s);
    setLabel("Bad Id", "x", s);
    expect(seen).toEqual([]);
  });

  it("is not raised when storage refuses the write or is absent", () => {
    const seen = listen();
    setLabel("a", "x", throwing);
    togglePin("a", throwing);
    rememberNames([{ id: "a", title: "one", source: "native" }], throwing);
    setLabel("a", "x", null);
    expect(seen).toEqual([]);
  });
});

describe("cleanLabel invisibles", () => {
  it("strips zero-width and bidi characters so an all-invisible label is empty", () => {
    expect(cleanLabel("\u200B\u202E\u2066")).toBe("");
    expect(cleanLabel("a\u200Bb\u202Ec")).toBe("abc");
  });
});
