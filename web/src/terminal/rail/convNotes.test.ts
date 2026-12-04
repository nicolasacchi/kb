import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  MAX_NOTES_PER_SESSION,
  MAX_NOTE_CHARS,
  MAX_NOTE_SESSIONS,
  NOTE_INDEX_KEY,
  NOTE_KEY_PREFIX,
  cleanNote,
  deleteNote,
  readNotes,
  resetNotesForTests,
  setNote,
} from "./convNotes";

class MemStorage implements Storage {
  private m = new Map<string, string>();
  get length(): number {
    return this.m.size;
  }
  clear(): void {
    this.m.clear();
  }
  getItem(k: string): string | null {
    return this.m.get(k) ?? null;
  }
  key(i: number): string | null {
    return Array.from(this.m.keys())[i] ?? null;
  }
  removeItem(k: string): void {
    this.m.delete(k);
  }
  setItem(k: string, v: string): void {
    this.m.set(k, v);
  }
  keys(): string[] {
    return Array.from(this.m.keys());
  }
}

const tid = (i: number): string => `t-${i.toString(16).padStart(12, "0")}`;
let store: MemStorage;

beforeEach(() => {
  store = new MemStorage();
  resetNotesForTests(store);
});
afterEach(() => {
  resetNotesForTests(undefined);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("note text", () => {
  it("trims, turns tabs and newlines into spaces and drops other control characters", () => {
    expect(cleanNote("  a\tb\nc\r\nd\u0000e\u0007f \u009f")).toBe("a b c def");
    expect(cleanNote("\n\t ")).toBe("");
  });
});

describe("the note store", () => {
  it("saves, edits and reads a note under the per-session key as a turn-id map", () => {
    expect(setNote("s1", tid(2), "  remember this  ")).toBe("saved");
    expect(readNotes("s1")).toEqual({ [tid(2)]: "remember this" });
    expect(JSON.parse(store.getItem(`${NOTE_KEY_PREFIX}s1`) as string)).toEqual({ [tid(2)]: "remember this" });
    expect(setNote("s1", tid(2), "changed")).toBe("saved");
    expect(readNotes("s1")).toEqual({ [tid(2)]: "changed" });
    expect(JSON.parse(store.getItem(NOTE_INDEX_KEY) as string)).toEqual(["s1"]);
  });

  it("keeps a stable reference until something changes", () => {
    setNote("s1", tid(1), "a");
    const a = readNotes("s1");
    expect(readNotes("s1")).toBe(a);
    setNote("s1", tid(1), "a");
    expect(readNotes("s1")).toBe(a);
    setNote("s1", tid(1), "b");
    expect(readNotes("s1")).not.toBe(a);
  });

  it("an empty note deletes; deleting the last note removes the key and the index entry", () => {
    setNote("a", tid(1), "x");
    expect(setNote("a", tid(1), "   ")).toBe("deleted");
    expect(readNotes("a")).toEqual({});
    expect(store.getItem(`${NOTE_KEY_PREFIX}a`)).toBeNull();
    expect(store.getItem(NOTE_INDEX_KEY)).toBeNull();
    setNote("a", tid(1), "x");
    setNote("a", tid(2), "y");
    expect(deleteNote("a", tid(1))).toBe("deleted");
    expect(readNotes("a")).toEqual({ [tid(2)]: "y" });
  });

  it("deleting a note that does not exist writes nothing", () => {
    const set = vi.spyOn(store, "setItem");
    const rm = vi.spyOn(store, "removeItem");
    expect(deleteNote("a", tid(1))).toBe("deleted");
    expect(setNote("a", tid(1), "")).toBe("deleted");
    expect(set).not.toHaveBeenCalled();
    expect(rm).not.toHaveBeenCalled();
  });

  it("refuses an invalid turn id or an empty sid and writes nothing", () => {
    expect(setNote("s1", "t-NOPE", "x")).toBe("invalid");
    expect(setNote("s1", "", "x")).toBe("invalid");
    expect(setNote("", tid(1), "x")).toBe("invalid");
    expect(deleteNote("s1", "nope")).toBe("invalid");
    expect(store.keys()).toEqual([]);
  });

  it("accepts a short or uppercase server id", () => {
    expect(setNote("s1", "t-abc", "x")).toBe("saved");
    expect(setNote("s1", "t-ABCDEF012345", "y")).toBe("saved");
    expect(Object.keys(readNotes("s1"))).toEqual(["t-abc", "t-ABCDEF012345"]);
  });

  it("caps a note at 280 characters: exactly 280 saves, 281 is refused and the old text stays", () => {
    expect(setNote("s", tid(1), "x".repeat(MAX_NOTE_CHARS))).toBe("saved");
    expect(setNote("s", tid(1), "y".repeat(MAX_NOTE_CHARS + 1))).toBe("too-long");
    expect(readNotes("s")[tid(1)]).toBe("x".repeat(MAX_NOTE_CHARS));
  });

  it("caps a session at 100 notes: the 101st is refused, editing and deleting still work", () => {
    for (let i = 0; i < MAX_NOTES_PER_SESSION; i += 1) expect(setNote("s", tid(i), `n${i}`)).toBe("saved");
    expect(setNote("s", tid(5000), "one too many")).toBe("capped");
    expect(Object.keys(readNotes("s"))).toHaveLength(MAX_NOTES_PER_SESSION);
    expect(setNote("s", tid(0), "edited at the cap")).toBe("saved");
    expect(deleteNote("s", tid(1))).toBe("deleted");
    expect(setNote("s", tid(5000), "now fits")).toBe("saved");
  });

  it("holds at most 100 sessions: the oldest is evicted, a touched session survives", () => {
    for (let i = 0; i < MAX_NOTE_SESSIONS; i += 1) setNote(`s${i}`, tid(1), "x");
    setNote("s0", tid(2), "touched");
    setNote("s100", tid(1), "newest");
    expect(store.getItem(`${NOTE_KEY_PREFIX}s1`)).toBeNull();
    expect(readNotes("s1")).toEqual({});
    expect(Object.keys(readNotes("s0"))).toHaveLength(2);
    expect(readNotes("s100")).toEqual({ [tid(1)]: "newest" });
    expect(JSON.parse(store.getItem(NOTE_INDEX_KEY) as string)).toHaveLength(MAX_NOTE_SESSIONS);
    expect(store.keys().filter((k) => k.startsWith(NOTE_KEY_PREFIX))).toHaveLength(MAX_NOTE_SESSIONS);
  });

  it("sessions are isolated from each other", () => {
    setNote("a", tid(1), "for a");
    setNote("b", tid(1), "for b");
    expect(readNotes("a")).toEqual({ [tid(1)]: "for a" });
    expect(readNotes("b")).toEqual({ [tid(1)]: "for b" });
    expect(readNotes("c")).toEqual({});
  });

  it("corrupt JSON reads as empty; invalid ids, non-strings, oversize text and surplus entries are dropped", () => {
    store.setItem(`${NOTE_KEY_PREFIX}bad`, "{not json");
    resetNotesForTests(store);
    expect(readNotes("bad")).toEqual({});
    store.setItem(`${NOTE_KEY_PREFIX}arr`, JSON.stringify([tid(1)]));
    expect(readNotes("arr")).toEqual({});
    store.setItem(`${NOTE_KEY_PREFIX}null`, "null");
    expect(readNotes("null")).toEqual({});
    const many: Record<string, unknown> = { garbage: "x", [tid(1)]: 7, [tid(2)]: "x".repeat(MAX_NOTE_CHARS + 1), [tid(3)]: "  ", [tid(4)]: "kept" };
    for (let i = 0; i < 200; i += 1) many[tid(i + 100)] = `n${i}`;
    store.setItem(`${NOTE_KEY_PREFIX}many`, JSON.stringify(many));
    const got = readNotes("many");
    expect(Object.keys(got)).toHaveLength(MAX_NOTES_PER_SESSION);
    expect(got[tid(4)]).toBe("kept");
    expect(got.garbage).toBeUndefined();
    expect(got[tid(1)]).toBeUndefined();
    expect(got[tid(2)]).toBeUndefined();
    expect(got[tid(3)]).toBeUndefined();
  });

  it("a corrupt index does not stop a write", () => {
    store.setItem(NOTE_INDEX_KEY, "][");
    expect(setNote("s", tid(1), "x")).toBe("saved");
    expect(JSON.parse(store.getItem(NOTE_INDEX_KEY) as string)).toEqual(["s"]);
  });

  it("storage that throws on get, set and remove falls back to memory and keeps working", () => {
    const boom = new MemStorage();
    vi.spyOn(boom, "getItem").mockImplementation(() => {
      throw new Error("denied");
    });
    vi.spyOn(boom, "setItem").mockImplementation(() => {
      throw new Error("quota");
    });
    vi.spyOn(boom, "removeItem").mockImplementation(() => {
      throw new Error("denied");
    });
    resetNotesForTests(boom);
    expect(setNote("s", tid(1), "one")).toBe("saved");
    expect(setNote("s", tid(2), "two")).toBe("saved");
    expect(readNotes("s")).toEqual({ [tid(1)]: "one", [tid(2)]: "two" });
    expect(deleteNote("s", tid(1))).toBe("deleted");
    expect(readNotes("s")).toEqual({ [tid(2)]: "two" });
    expect(deleteNote("s", tid(2))).toBe("deleted");
    expect(readNotes("s")).toEqual({});
    expect(boom.keys()).toEqual([]);
  });

  it("one refused write does not hide what was already persisted", () => {
    const quota = new MemStorage();
    resetNotesForTests(quota);
    setNote("a", tid(1), "a1");
    setNote("b", tid(2), "b2");
    const real = quota.setItem.bind(quota);
    vi.spyOn(quota, "setItem").mockImplementation((k: string, v: string) => {
      if (k.endsWith(":c")) throw new Error("quota");
      real(k, v);
    });
    expect(setNote("c", tid(3), "c3")).toBe("saved");
    resetNotesForTests(quota);
    expect(readNotes("a")).toEqual({ [tid(1)]: "a1" });
    expect(readNotes("b")).toEqual({ [tid(2)]: "b2" });
    expect(setNote("a", tid(4), "a4")).toBe("saved");
    expect(JSON.parse(quota.getItem(`${NOTE_KEY_PREFIX}a`) as string)).toEqual({ [tid(1)]: "a1", [tid(4)]: "a4" });
  });

  it("absent storage also works from memory", () => {
    resetNotesForTests(null);
    expect(setNote("s", tid(3), "mem")).toBe("saved");
    expect(readNotes("s")).toEqual({ [tid(3)]: "mem" });
  });

  it("never touches the network and stores no key outside its own family", () => {
    const f = vi.fn();
    vi.stubGlobal("fetch", f);
    setNote("s", tid(1), "private text");
    setNote("s", tid(1), "");
    setNote("s", tid(2), "more");
    expect(f).not.toHaveBeenCalled();
    expect(store.keys().every((k) => k.startsWith("kb-term-conv-notes"))).toBe(true);
  });
});
