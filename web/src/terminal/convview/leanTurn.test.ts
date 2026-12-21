// TOOLVIEW - `sameItem` compares a tool call's typed `view` whole, so a refetch that gains or
// upgrades one replaces the held item; the size accounting never reads it. Content is invented.

import { describe, expect, it } from "vitest";
import type { Item } from "../../api/generated/Item";
import { resultSize, sameItem } from "./leanTurn";

type ToolItem = Extract<Item, { item: "ToolCall" }>;
type View = NonNullable<ToolItem["view"]>;

const call = (over: Partial<ToolItem> = {}): ToolItem => ({
  item: "ToolCall",
  name: "Edit",
  kind: "file",
  headline: "f.ts",
  input_view: { kind: "Small", pretty: "" },
  result: { preview: "edited", is_error: false, raw: "body" },
  unpaired: false,
  path_for_link: null,
  ...over,
});

const diff = (lines: string[] = ["-old", "+new"]): View => ({
  view: "diff",
  path: "f.ts",
  hunks: [{ old_start: 1, new_start: 1, lines }],
  added: 1,
  removed: 1,
  synthesized: false,
  truncated: false,
});

const todo = (state: "pending" | "active" | "done"): View => ({
  view: "todo",
  items: [{ text: "Write the parser", state, group: null }],
  truncated: false,
});

describe("sameItem and the typed view (TOOLVIEW)", () => {
  it("two calls without a view are the same, as before", () => {
    expect(sameItem(call(), call())).toBe(true);
  });

  it("identical views (separate objects) are the same", () => {
    expect(sameItem(call({ view: diff() }), call({ view: diff() }))).toBe(true);
    expect(sameItem(call({ view: todo("active") }), call({ view: todo("active") }))).toBe(true);
  });

  it("a view on one side only is a difference, either way round", () => {
    expect(sameItem(call(), call({ view: diff() }))).toBe(false);
    expect(sameItem(call({ view: diff() }), call())).toBe(false);
  });

  it("items differing only in their view are not the same", () => {
    expect(sameItem(call({ view: diff() }), call({ view: diff(["-old", "+newer"]) }))).toBe(false);
    expect(sameItem(call({ view: diff() }), call({ view: { ...diff(), synthesized: true } as View }))).toBe(false);
    expect(sameItem(call({ view: todo("active") }), call({ view: todo("done") }))).toBe(false);
    expect(sameItem(call({ view: diff() }), call({ view: todo("done") }))).toBe(false);
  });

  it("a lean stub of the held body is still the same item when the views match, and not when they differ", () => {
    const stub = (view: View): ToolItem =>
      call({ view, result: { preview: "edited", is_error: false, raw: "", raw_truncated: true, raw_bytes: 4 } as never });
    expect(sameItem(call({ view: diff() }), stub(diff()))).toBe(true);
    expect(sameItem(call({ view: diff() }), stub(diff(["-old", "+newer"])))).toBe(false);
  });
});

describe("resultSize", () => {
  it("reads the result alone: a view adds nothing to it", () => {
    const plain = call();
    const typed = call({ view: diff(Array.from({ length: 50 }, (_, i) => `+line ${i}`)) });
    expect(resultSize(typed.result!)).toBe(resultSize(plain.result!));
    expect(resultSize(plain.result!)).toBe(4);
  });
});
