// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  FOLD_WORK_KEY,
  FONT_KEY,
  FULL_KEY,
  KINDS_KEY,
  STRIP_KEY,
  WIDTH_KEY,
  getFoldWork,
  getFont,
  getFull,
  getKinds,
  getPrefsSnapshot,
  getStrip,
  getWidth,
  prefs,
  resetPrefsSnapshotForTests,
  setFoldWork,
  setFont,
  setFull,
  setKinds,
  setStrip,
  setWidth,
  type StorageLike,
} from "./convViewPrefs";
import { READING } from "./convWidth";

function mem(seed: Record<string, string> = {}): StorageLike & { data: Map<string, string> } {
  const data = new Map(Object.entries(seed));
  return {
    data,
    getItem: (k) => data.get(k) ?? null,
    setItem: (k, v) => void data.set(k, v),
    removeItem: (k) => void data.delete(k),
  };
}

const throwing: StorageLike = {
  getItem: () => {
    throw new Error("denied");
  },
  setItem: () => {
    throw new Error("denied");
  },
  removeItem: () => {
    throw new Error("denied");
  },
};

describe("text size", () => {
  it("is a whole px from 10 to 28; null clears it", () => {
    const s = mem();
    setFont(18, s);
    expect(s.data.get(FONT_KEY)).toBe("18");
    for (const bad of [9, 29, 14.5, Number.NaN]) setFont(bad, s);
    expect(getFont(s)).toBe(18);
    setFont(null, s);
    expect(s.data.has(FONT_KEY)).toBe(false);
  });

  it("a stored value outside that reads as absent", () => {
    for (const bad of ["9", "29", "14.5", "\"18\"", "{", "null"]) expect(getFont(mem({ [FONT_KEY]: bad })), bad).toBeNull();
  });
});

describe("width", () => {
  it("is characters per line, or full with the characters to go back to; the reading width removes the key", () => {
    const s = mem();
    expect(getWidth(s)).toEqual(READING);
    setWidth({ ch: 82.5, full: true }, s);
    expect(getWidth(s)).toEqual({ ch: 82.5, full: true });
    setWidth({ ch: 5, full: false }, s);
    expect(getWidth(s)).toEqual({ ch: 82.5, full: true });
    setWidth(READING, s);
    expect(s.data.has(WIDTH_KEY)).toBe(false);
  });

  it("anything else that is stored reads as the reading width", () => {
    for (const bad of ["{", "null", "120", '{"ch":"120"}', '{"ch":59}', '{"ch":1001}', '{"full":true}']) expect(getWidth(mem({ [WIDTH_KEY]: bad })), bad).toEqual(READING);
    expect(getWidth(throwing)).toEqual(READING);
  });
});

describe("full screen", () => {
  it("is the default, and the choice is stored as 1 or 0", () => {
    const s = mem();
    expect(getFull(s)).toBe(true);
    setFull(false, s);
    expect(s.data.get(FULL_KEY)).toBe("0");
    expect(getFull(s)).toBe(false);
    setFull(true, s);
    expect(s.data.get(FULL_KEY)).toBe("1");
    expect(getFull(mem({ [FULL_KEY]: "{nope" }))).toBe(true);
  });
});

describe("kinds", () => {
  it("stores an opaque string record and validates values", () => {
    const s = mem();
    setKinds({ tool: "collapsed", think: "x".repeat(33), "bad key!": "open" }, s);
    expect(getKinds(s)).toEqual({ tool: "collapsed" });
    setKinds({}, s);
    expect(s.data.has(KINDS_KEY)).toBe(false);
  });

  it("is bounded", () => {
    const s = mem();
    const big: Record<string, string> = {};
    for (let i = 0; i < 100; i += 1) big[`k${i}`] = "v";
    setKinds(big, s);
    expect(Object.keys(getKinds(s))).toHaveLength(64);
  });

  it("drops non-string values from a hand-edited store", () => {
    expect(getKinds(mem({ [KINDS_KEY]: JSON.stringify({ a: 1, b: "ok", c: null }) }))).toEqual({ b: "ok" });
  });
});

describe("strip", () => {
  it("accepts a finite integer 4..200 only", () => {
    const s = mem();
    setStrip(12, s);
    expect(getStrip(s)).toBe(12);
    setStrip(3, s);
    setStrip(201, s);
    setStrip(Number.NaN, s);
    expect(getStrip(s)).toBe(12);
    setStrip(null, s);
    expect(getStrip(s)).toBeNull();
    expect(s.data.has(STRIP_KEY)).toBe(false);
  });

  it("reads a bad stored value as absent", () => {
    for (const bad of ["3", "201", "7.5", "\"9\"", "null", "NaN", "x"]) expect(getStrip(mem({ [STRIP_KEY]: bad }))).toBeNull();
    expect(getStrip(mem({ [STRIP_KEY]: "4" }))).toBe(4);
    expect(getStrip(mem({ [STRIP_KEY]: "200" }))).toBe(200);
  });
});

describe("fold work", () => {
  it("is on when absent, round-trips, and stores only the off state", () => {
    const s = mem();
    expect(getFoldWork(s)).toBe(true);
    setFoldWork(false, s);
    expect(getFoldWork(s)).toBe(false);
    expect(s.data.get(FOLD_WORK_KEY)).toBe("false");
    setFoldWork(true, s);
    expect(getFoldWork(s)).toBe(true);
    expect(s.data.has(FOLD_WORK_KEY)).toBe(false);
  });

  it("a corrupt or foreign stored value reads as on", () => {
    for (const bad of ["{nope", "\"false\"", "0", "null", "[]", "", "true"]) expect(getFoldWork(mem({ [FOLD_WORK_KEY]: bad })), bad).toBe(true);
    expect(getFoldWork(mem({ [FOLD_WORK_KEY]: "false" }))).toBe(false);
  });

  it("a storage that cannot be read reads as on, and a failed write is silent", () => {
    expect(getFoldWork(throwing)).toBe(true);
    expect(getFoldWork(null)).toBe(true);
    expect(() => setFoldWork(false, throwing)).not.toThrow();
  });
});

describe("storage failures degrade silently", () => {
  it("reads and writes never throw", () => {
    expect(() => {
      setKinds({ a: "b" }, throwing);
      setStrip(10, throwing);
      setFont(18, throwing);
      setFull(false, throwing);
    }).not.toThrow();
    expect(getKinds(throwing)).toEqual({});
    expect(getStrip(throwing)).toBeNull();
    expect(getFont(throwing)).toBeNull();
    expect(getFull(throwing)).toBe(true);
  });
});

describe("live store", () => {
  beforeEach(() => {
    localStorage.clear();
    resetPrefsSnapshotForTests();
  });
  afterEach(() => localStorage.clear());

  it("returns the same snapshot object until a value changes", () => {
    const a = getPrefsSnapshot();
    expect(getPrefsSnapshot()).toBe(a);
    prefs.setStrip(10);
    const b = getPrefsSnapshot();
    expect(b).not.toBe(a);
    expect(b.strip).toBe(10);
    prefs.setStrip(10);
    expect(getPrefsSnapshot()).toBe(b);
  });

  it("the work fold is in the snapshot: on by default, replaced only when it changes", () => {
    const a = getPrefsSnapshot();
    expect(a.foldWork).toBe(true);
    prefs.setFoldWork(true);
    expect(getPrefsSnapshot()).toBe(a);
    prefs.setFoldWork(false);
    const b = getPrefsSnapshot();
    expect(b).not.toBe(a);
    expect(b.foldWork).toBe(false);
    expect(localStorage.getItem(FOLD_WORK_KEY)).toBe("false");
  });

  it("a storage event from another tab refreshes subscribers", async () => {
    const { createElement } = await import("react");
    const { act } = await import("react");
    const { createRoot } = await import("react-dom/client");
    const { useConvViewPrefs } = await import("./convViewPrefs");
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const seen: Array<number | null> = [];
    const folds: boolean[] = [];
    function Probe(): null {
      const p = useConvViewPrefs();
      seen.push(p.strip);
      folds.push(p.foldWork);
      return null;
    }
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => root.render(createElement(Probe)));
    expect(seen.at(-1)).toBeNull();
    localStorage.setItem(STRIP_KEY, "14");
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: STRIP_KEY }));
    });
    expect(seen.at(-1)).toBe(14);
    // An unrelated key does not re-render.
    const n = seen.length;
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: "other" }));
    });
    expect(seen).toHaveLength(n);
    // The work fold is one of the view's own keys: another tab turning it off reaches this one.
    expect(folds.at(-1)).toBe(true);
    localStorage.setItem(FOLD_WORK_KEY, "false");
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: FOLD_WORK_KEY }));
    });
    expect(folds.at(-1)).toBe(false);
    act(() => root.unmount());
  });
});
