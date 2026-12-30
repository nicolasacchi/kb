import { describe, expect, it } from "vitest";
import { askFacts, termAsks, termState } from "./asks";

describe("the one answer to whether a terminal waits", () => {
  it.each<[boolean, boolean | null | undefined, boolean]>([
    // list, live row, waits
    [true, undefined, true],
    [false, null, false],
    [true, false, false],
    [false, true, true],
    [true, true, true],
  ])("the list says %s, the live row %s: %s", (list, live, want) => {
    expect(termAsks({ blocked: list }, typeof live === "boolean" ? { blocked: live, state: "working" } : live)).toBe(want);
  });

  it("the state is the live row's, else the list's, else unknown", () => {
    expect(termState({ state: "working" }, { blocked: false, state: "waiting" })).toBe("waiting");
    expect(termState({ state: "working" }, null)).toBe("working");
    expect(termState({}, null)).toBeNull();
  });

  it("a fact that a daemon does not send is not so", () => {
    expect(askFacts(undefined)).toEqual({ unsure: false, stopped: false });
    expect(askFacts({ asks_unsure: "yes" })).toEqual({ unsure: false, stopped: false });
    expect(askFacts({ asks_unsure: true, stopped: true })).toEqual({ unsure: true, stopped: true });
  });
});
