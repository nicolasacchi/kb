import { describe, expect, it } from "vitest";
import type { RecallHit } from "../api/client";
import { memorySortOf, orderLoaded, type MemorySort } from "./memorySort";

const row = (id: string, over: Partial<RecallHit>) => ({ id, recall_count: 0, ...over }) as RecallHit;

// In the order a search answers: best match first.
const HITS = [
  row("old", { age_days: 90, recall_count: 4, last_recalled_at: 100, read_pct: 80 }),
  row("new", { age_days: 1 }),
  row("hot", { age_days: 30, recall_count: 2, last_recalled_at: 300 }),
  row("undated", { recall_count: 1, last_recalled_at: 200, read_pct: 10 }),
];

describe("orderLoaded", () => {
  it.each<[MemorySort, string]>([
    ["strongest", "old new hot undated"],
    ["newest", "new hot old undated"],
    ["last-recalled", "hot undated old new"],
    ["least-recalled", "new undated hot old"],
    ["unverified", "hot old undated new"],
  ])("%s", (sort, ids) => {
    expect(orderLoaded(HITS, sort).map((h) => h.id).join(" ")).toBe(ids);
  });
});

describe("memorySortOf", () => {
  it("reads an address, and falls back to the default order", () => {
    expect(memorySortOf("last-recalled")).toBe("last-recalled");
    expect(memorySortOf(null)).toBe("strongest");
    expect(memorySortOf("loudest")).toBe("strongest");
  });
});
