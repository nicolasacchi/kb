import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  BM_INDEX_KEY,
  BM_KEY_PREFIX,
  MAX_BOOKMARKS_PER_SESSION,
  MAX_BOOKMARK_SESSIONS,
  isTurnId,
  readBookmarks,
  resetBookmarksForTests,
  toggleBookmark,
} from "./convBookmarks";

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
  resetBookmarksForTests(store);
});
afterEach(() => {
  resetBookmarksForTests(undefined);
  vi.unstubAllGlobals();
});

describe("turn id grammar", () => {
  it("accepts t- plus one to twelve hex digits of either case, exactly what the server can emit", () => {
    expect(isTurnId(tid(1))).toBe(true);
    for (const ok of ["t-abc", "t-ABCDEF012345", "t-0123456789ab", "t-0", "t-12345"]) expect(isTurnId(ok)).toBe(true);
    for (const bad of ["t-", "t-xyz", "t-0123456789abc", "T-abc", "t-abc\n", "x-0123456789ab", "", "t-0123456789ag", "t-ab c", " t-abc", 12, null]) {
      expect(isTurnId(bad)).toBe(false);
    }
  });
});

describe("the bookmark store", () => {
  it("adds and removes, keeps insertion order, and writes only turn ids under the per-session key", () => {
    expect(toggleBookmark("s1", tid(2))).toBe("added");
    expect(toggleBookmark("s1", tid(1))).toBe("added");
    expect(readBookmarks("s1")).toEqual([tid(2), tid(1)]);
    expect(JSON.parse(store.getItem(`${BM_KEY_PREFIX}s1`) as string)).toEqual([tid(2), tid(1)]);
    expect(toggleBookmark("s1", tid(2))).toBe("removed");
    expect(readBookmarks("s1")).toEqual([tid(1)]);
  });

  it("toggles a short or uppercase server id like any other", () => {
    expect(toggleBookmark("s1", "t-abc")).toBe("added");
    expect(toggleBookmark("s1", "t-ABCDEF012345")).toBe("added");
    expect(readBookmarks("s1")).toEqual(["t-abc", "t-ABCDEF012345"]);
    expect(toggleBookmark("s1", "t-abc")).toBe("removed");
  });

  it("refuses an invalid id or an empty sid and writes nothing", () => {
    expect(toggleBookmark("s1", "t-NOPE")).toBe("invalid");
    expect(toggleBookmark("", tid(1))).toBe("invalid");
    expect(store.keys()).toEqual([]);
  });

  it("sessions are isolated from each other", () => {
    toggleBookmark("a", tid(1));
    toggleBookmark("b", tid(2));
    expect(readBookmarks("a")).toEqual([tid(1)]);
    expect(readBookmarks("b")).toEqual([tid(2)]);
    expect(readBookmarks("c")).toEqual([]);
  });

  it("removing the last bookmark deletes the key and the index entry", () => {
    toggleBookmark("a", tid(1));
    toggleBookmark("a", tid(1));
    expect(store.getItem(`${BM_KEY_PREFIX}a`)).toBeNull();
    expect(store.getItem(BM_INDEX_KEY)).toBeNull();
  });

  it("caps a session at 200 ids: the 201st is refused, removal still works", () => {
    for (let i = 0; i < MAX_BOOKMARKS_PER_SESSION; i += 1) expect(toggleBookmark("s", tid(i))).toBe("added");
    expect(toggleBookmark("s", tid(5000))).toBe("capped");
    expect(readBookmarks("s")).toHaveLength(MAX_BOOKMARKS_PER_SESSION);
    expect(toggleBookmark("s", tid(0))).toBe("removed");
    expect(toggleBookmark("s", tid(5000))).toBe("added");
  });

  it("holds at most 100 sessions: the oldest session is evicted, a touched session survives", () => {
    for (let i = 0; i < MAX_BOOKMARK_SESSIONS; i += 1) toggleBookmark(`s${i}`, tid(1));
    // s0 is touched again, so s1 is now the oldest.
    toggleBookmark("s0", tid(2));
    toggleBookmark("s100", tid(1));
    expect(store.getItem(`${BM_KEY_PREFIX}s1`)).toBeNull();
    expect(readBookmarks("s1")).toEqual([]);
    expect(readBookmarks("s0")).toEqual([tid(1), tid(2)]);
    expect(readBookmarks("s100")).toEqual([tid(1)]);
    expect(JSON.parse(store.getItem(BM_INDEX_KEY) as string)).toHaveLength(MAX_BOOKMARK_SESSIONS);
    expect(store.keys().filter((k) => k.startsWith(BM_KEY_PREFIX))).toHaveLength(MAX_BOOKMARK_SESSIONS);
  });

  it("corrupt JSON reads as empty; invalid, duplicate and surplus stored ids are filtered", () => {
    store.setItem(`${BM_KEY_PREFIX}bad`, "{not json");
    resetBookmarksForTests(store);
    expect(readBookmarks("bad")).toEqual([]);
    store.setItem(`${BM_KEY_PREFIX}notarray`, JSON.stringify({ a: 1 }));
    expect(readBookmarks("notarray")).toEqual([]);
    const many = [tid(1), tid(1), "garbage", 7, ...Array.from({ length: 300 }, (_, i) => tid(i + 10))];
    store.setItem(`${BM_KEY_PREFIX}many`, JSON.stringify(many));
    const got = readBookmarks("many");
    expect(got).toHaveLength(MAX_BOOKMARKS_PER_SESSION);
    expect(got[0]).toBe(tid(1));
    expect(got.every(isTurnId)).toBe(true);
  });

  it("a corrupt index does not stop a write", () => {
    store.setItem(BM_INDEX_KEY, "][");
    expect(toggleBookmark("s", tid(1))).toBe("added");
    expect(JSON.parse(store.getItem(BM_INDEX_KEY) as string)).toEqual(["s"]);
  });

  it("storage that throws falls back to memory and keeps working", () => {
    const boom = new MemStorage();
    vi.spyOn(boom, "getItem").mockImplementation(() => {
      throw new Error("denied");
    });
    vi.spyOn(boom, "setItem").mockImplementation(() => {
      throw new Error("quota");
    });
    resetBookmarksForTests(boom);
    expect(toggleBookmark("s", tid(1))).toBe("added");
    expect(toggleBookmark("s", tid(2))).toBe("added");
    expect(readBookmarks("s")).toEqual([tid(1), tid(2)]);
    expect(toggleBookmark("s", tid(1))).toBe("removed");
    expect(readBookmarks("s")).toEqual([tid(2)]);
    expect(boom.keys()).toEqual([]);
  });

  it("one refused write does not hide what was already persisted", () => {
    const quota = new MemStorage();
    resetBookmarksForTests(quota);
    expect(toggleBookmark("a", tid(1))).toBe("added");
    expect(toggleBookmark("b", tid(2))).toBe("added");
    const real = quota.setItem.bind(quota);
    vi.spyOn(quota, "setItem").mockImplementation((k: string, v: string) => {
      if (k.endsWith(":c")) throw new Error("quota");
      real(k, v);
    });
    expect(toggleBookmark("c", tid(3))).toBe("added");
    resetBookmarksForTests(quota);
    expect(readBookmarks("a")).toEqual([tid(1)]);
    expect(readBookmarks("b")).toEqual([tid(2)]);
    // Writes to the other keys still reach the storage.
    expect(toggleBookmark("a", tid(4))).toBe("added");
    expect(JSON.parse(quota.getItem(BM_KEY_PREFIX + "a") as string)).toEqual([tid(1), tid(4)]);
  });

  it("absent storage also works from memory", () => {
    resetBookmarksForTests(null);
    expect(toggleBookmark("s", tid(3))).toBe("added");
    expect(readBookmarks("s")).toEqual([tid(3)]);
  });

  it("never touches the network", () => {
    const f = vi.fn();
    vi.stubGlobal("fetch", f);
    toggleBookmark("s", tid(1));
    toggleBookmark("s", tid(1));
    expect(f).not.toHaveBeenCalled();
  });
});
