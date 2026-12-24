import { describe, expect, it } from "vitest";
import type { HistoryEntry } from "../api/history";
import { progressOf } from "./useReadingProgress";

const open = (artifact_id: string, over: Partial<HistoryEntry>): HistoryEntry => ({
  id: 1,
  kind: "open",
  artifact_id,
  query: null,
  comment_id: null,
  scroll_y: 0,
  scroll_y_max: 0,
  scroll_max: 0,
  started_at: 0,
  updated_at: 0,
  title: null,
  ...over,
});

describe("progressOf", () => {
  it("shows the furthest point, not how far the newest visit scrolled", () => {
    const m = progressOf([
      open("a", { scroll_y_max: 0, scroll_max: 1000, read_pct: 60, read_state: "in_progress" }),
    ]);
    expect(m.get("a")).toEqual({ pct: 60, isDone: false });
  });

  it("a document read by mark is done at any percentage; an unread one shows nothing", () => {
    const m = progressOf([
      open("done", { read_pct: 30, read_state: "read" }),
      open("unread", { read_pct: 0, read_state: "unread", scroll_y_max: 900, scroll_max: 1000 }),
      open("opened", { read_pct: 0, read_state: "in_progress" }),
      open("someone-else", { scroll_y_max: 900, scroll_max: 1000, user: "bob" }),
    ]);
    expect([...m]).toEqual([["done", { pct: 30, isDone: true }]]);
  });
});
