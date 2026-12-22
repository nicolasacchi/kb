import { afterEach, describe, expect, it, vi } from "vitest";
import {
  LABELS_KEY,
  MAX_LABEL_CHARS,
  MAX_PREFS,
  NAMES_KEY,
  PINS_KEY,
  PREFS_EVENT,
  loadPrefs,
  prunePrefs,
  cleanLabel,
  rememberNames,
  rememberOscTitle,
  setLabel,
  togglePin,
  type StorageLike,
} from "./termPrefs";

function mem(init: Record<string, string> = {}): StorageLike & {
  data: Map<string, string>;
  writes: number;
} {
  const data = new Map(Object.entries(init));
  const s = {
    data,
    writes: 0,
    getItem: (k: string) => data.get(k) ?? null,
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
    expect(() => rememberOscTitle("a", "x", throwing)).not.toThrow();
    expect(() => rememberNames([{ id: "a", title: "x", source: "native" }], throwing)).not.toThrow();
    expect(() => prunePrefs([], throwing)).not.toThrow();
  });
  it("no storage at all is empty prefs", () => {
    expect(loadPrefs(null)).toEqual({ labels: {}, pins: new Set(), names: {} });
    expect(() => setLabel("a", "x", null)).not.toThrow();
    expect(() => rememberOscTitle("a", "x", null)).not.toThrow();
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
    rememberOscTitle("Bad Id", "x", s);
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
    rememberOscTitle("c", "three", s);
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
  it("stores the title on the entry's osc, before any name is known", () => {
    const s = mem();
    rememberOscTitle("a", "Wire the rail", s);
    expect(loadPrefs(s).names.a).toMatchObject({ name: "", source: "osc", osc: "Wire the rail" });
  });

  it("a spinner frame is not a change: one write for a whole animation", () => {
    const s = mem();
    rememberOscTitle("a", "\u2733 Wire the rail", s);
    expect(loadPrefs(s).names.a.osc).toBe("Wire the rail");
    const before = s.writes;
    for (const frame of ["\u2810", "\u2802", "\u2820", "\u00B7", "\u2733"]) rememberOscTitle("a", `${frame} Wire the rail`, s);
    rememberOscTitle("a", "  Wire\tthe rail\u0007 ", s);
    expect(s.writes).toBe(before);
    rememberOscTitle("a", "\u2810 Review the diff", s);
    expect(s.writes).toBe(before + 1);
    expect(loadPrefs(s).names.a.osc).toBe("Review the diff");
  });

  it("caps the title at 120 characters", () => {
    const s = mem();
    rememberOscTitle("a", "\u{1F600}".repeat(300), s);
    expect(Array.from(loadPrefs(s).names.a.osc ?? "").length).toBe(120);
  });

  it("a name learned later keeps the osc, and the osc keeps the name", () => {
    const s = mem();
    rememberOscTitle("a", "Wire the rail", s);
    rememberNames([{ id: "a", title: "Wire the rail", source: "osc" }], s);
    expect(loadPrefs(s).names.a).toMatchObject({ name: "Wire the rail", source: "osc", osc: "Wire the rail" });
    rememberOscTitle("a", "Review the diff", s);
    expect(loadPrefs(s).names.a).toMatchObject({ name: "Wire the rail", source: "osc", osc: "Review the diff" });
  });

  it("an empty title clears the osc and drops an entry left with nothing", () => {
    const s = mem();
    rememberOscTitle("a", "Wire the rail", s);
    rememberNames([{ id: "a", title: "Wire the rail", source: "osc" }], s);
    rememberOscTitle("b", "Other", s);
    rememberOscTitle("a", "", s);
    rememberOscTitle("b", " \u2810 ", s);
    const n = loadPrefs(s).names;
    expect(n.a).toEqual({ name: "Wire the rail", source: "osc", at: n.a.at });
    expect(n.b).toBeUndefined();
    const before = s.writes;
    rememberOscTitle("a", "", s);
    rememberOscTitle("never-seen", "", s);
    expect(s.writes).toBe(before);
  });

  it("evicts the oldest entry past MAX_PREFS", () => {
    const s = mem();
    for (let i = 0; i < MAX_PREFS + 2; i++) rememberOscTitle(`t${i}`, `title ${i}`, s);
    const n = loadPrefs(s).names;
    expect(Object.keys(n).length).toBe(MAX_PREFS);
    expect(n.t0).toBeUndefined();
    expect(n.t1).toBeUndefined();
    expect(n.t2.osc).toBe("title 2");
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
    rememberOscTitle("a", "title", s);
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

  it("is not raised when nothing was written", () => {
    const s = mem();
    rememberNames([{ id: "a", title: "one", source: "native" }], s);
    rememberOscTitle("a", "title", s);
    const seen = listen();
    rememberNames([{ id: "a", title: "one", source: "native" }], s);
    rememberOscTitle("a", "\u2810 title", s);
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
