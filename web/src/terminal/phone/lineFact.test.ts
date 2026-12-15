// TERMLEFT - the browser-local line fact: reducer table, per-terminal store, suppression pruning.

import { beforeEach, describe, expect, it } from "vitest";
import { guardCtx, isLeftSuppressed, keyLineEvent, lineFact, pruneLeftSuppressed, reduceLineFact, setLeftSuppressed, type LineEvent } from "./lineFact";

// The vitest environment here is node: give the module a Storage.
const mem = new Map<string, string>();
Object.defineProperty(globalThis, "localStorage", {
  configurable: true,
  value: {
    getItem: (k: string) => mem.get(k) ?? null,
    setItem: (k: string, v: string) => void mem.set(k, v),
    removeItem: (k: string) => void mem.delete(k),
    clear: () => mem.clear(),
    key: (i: number) => [...mem.keys()][i] ?? null,
    get length() {
      return mem.size;
    },
  },
});

beforeEach, describe, expect, it } from "vitest";
import { guardCtx, isLeftSuppressed, keyLineEvent, lineFact, pruneLeftSuppressed, reduceLineFact, setLeftSuppressed, type LineEvent } from "./lineFact";

// The vitest environment here is node: give the module a Storage.
const mem = new Map<string, string>();
(globalThis as { localStorage?: unknown }).localStorage = {
  getItem: (k: string) => mem.get(k) ?? null,
  setItem: (k: string, v: string) => void mem.set(k, v),
  removeItem: (k: string) => void mem.delete(k),
  key: (i: number) => [...mem.keys()][i] ?? null,
  get length() {
    return mem.size;
  },
};

beforeEach(() => {
  mem.clear();
  lineFact.clear("t1");
  lineFact.clear("t2");
});

describe("reduceLineFact", () => {
  it("sets on every text-like event, from either state", () => {
    for (const kind of ["text", "paste", "composer-send-no-enter", "upload-path", "typed"] as const) {
      expect(reduceLineFact(false, { kind })).toBe(true);
      expect(reduceLineFact(true, { kind })).toBe(true);
    }
  });
  it("clears on submit, ctrl-c, ctrl-u and esc", () => {
    for (const kind of ["submit", "ctrl-c", "ctrl-u", "esc"] as const) {
      expect(reduceLineFact(true, { kind })).toBe(false);
      expect(reduceLineFact(false, { kind })).toBe(false);
    }
  });
  it("backspace leaves the fact as it was", () => {
    expect(reduceLineFact(true, { kind: "backspace" })).toBe(true);
    expect(reduceLineFact(false, { kind: "backspace" })).toBe(false);
  });
});

describe("the per-terminal store", () => {
  it("is per termId and clears", () => {
    const ev: LineEvent = { kind: "typed" };
    lineFact.feed("t1", ev);
    expect(lineFact.get("t1")).toBe(true);
    expect(lineFact.get("t2")).toBe(false);
    lineFact.feed("t1", { kind: "submit" });
    expect(lineFact.get("t1")).toBe(false);
    lineFact.set("t2", true);
    lineFact.clear("t2");
    expect(lineFact.get("t2")).toBe(false);
  });
  it("maps REST keys to events", () => {
    expect(keyLineEvent("Enter")).toEqual({ kind: "submit" });
    expect(keyLineEvent("C-c")).toEqual({ kind: "ctrl-c" });
    expect(keyLineEvent("C-u")).toEqual({ kind: "ctrl-u" });
    expect(keyLineEvent("Esc")).toEqual({ kind: "esc" });
    expect(keyLineEvent("Left")).toBeNull();
  });
});

describe("the do-not-ask flag", () => {
  it("is per terminal, feeds guardCtx and is pruned for a gone terminal", () => {
    setLeftSuppressed("t1");
    setLeftSuppressed("t2");
    expect(isLeftSuppressed("t1")).toBe(true);
    expect(guardCtx("t1")).toEqual({ lineNonEmpty: false, leftSuppressed: true });
    lineFact.set("t2", true);
    pruneLeftSuppressed(["t1"]);
    expect(isLeftSuppressed("t1")).toBe(true);
    expect(isLeftSuppressed("t2")).toBe(false);
    expect(lineFact.get("t2")).toBe(false);
  });
});
