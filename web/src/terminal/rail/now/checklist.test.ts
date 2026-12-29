import { describe, expect, it } from "vitest";
import type { Turn } from "../../../api/generated/Turn";
import { checklistLine, latestChecklist, olderChecklist } from "./checklist";

type State = "pending" | "active" | "done";

function turn(items: Turn["items"], over: Partial<Turn> = {}): Turn {
  return { id: "t-1", ordinal: 1, role: "assistant", ts: null, sidechain: false, agent_id: null, items, raw_lines: [], ...over };
}

const todo = (states: State[], truncated = false): Turn["items"][number] =>
  ({
    item: "ToolCall",
    name: "todo",
    view: { view: "todo", items: states.map((state, i) => ({ text: `step ${i + 1}`, state, group: null })), truncated },
  }) as unknown as Turn["items"][number];

describe("omp checklist", () => {
  it("counts the newest list and names the item being worked on", () => {
    const list = latestChecklist([turn([todo(["active", "pending"])]), turn([todo(["done", "active", "pending"])])]);
    expect(list && checklistLine(list)).toBe("1 of 3 · now: step 2");
  });

  it("says only the count when nothing is marked, and marks a cut list", () => {
    const list = latestChecklist([turn([todo(["done", "done"], true)])]);
    expect(list && checklistLine(list)).toBe("2 of 2+");
  });

  it("is absent without a todo call, after an emptied list, and for a subagent's list", () => {
    expect(latestChecklist([turn([{ item: "Prose", text: "hello" }])])).toBeUndefined();
    expect(latestChecklist([turn([todo(["active"])]), turn([todo([])])])).toBeNull();
    expect(latestChecklist([turn([todo(["active"])], { sidechain: true })])).toBeUndefined();
  });

  it("looks back past the loaded turns of a long session, a bounded way", async () => {
    const ranges: string[] = [];
    const found = await olderChecklist(100, async (range) => {
      ranges.push(range);
      return ranges.length === 2 ? [turn([todo(["done", "active"])])] : [];
    });
    expect(found && checklistLine(found)).toBe("1 of 2 · now: step 2");
    expect(ranges).toEqual(["60..99", "20..59"]);

    ranges.length = 0;
    const none = await olderChecklist(1000, async (range) => {
      ranges.push(range);
      return [];
    });
    expect(none).toBeNull();
    expect(ranges).toHaveLength(5);
  });
});
