import { beforeEach, describe, expect, it } from "vitest";
import { firstPromptWaits, resetFirstPromptStash, stashFirstPrompt, takeFirstPrompt } from "./firstPromptStash";

beforeEach(resetFirstPromptStash);

describe("firstPromptStash", () => {
  it("returns the text once, then undefined", () => {
    stashFirstPrompt("t1", "echo hi");
    expect(takeFirstPrompt("t1")).toBe("echo hi");
    expect(takeFirstPrompt("t1")).toBeUndefined();
  });
  it("knows which one waits for its tool, until it is taken or stashed anew", () => {
    stashFirstPrompt("t1", "one", true);
    stashFirstPrompt("t2", "two");
    expect([firstPromptWaits("t1"), firstPromptWaits("t2")]).toEqual([true, false]);
    takeFirstPrompt("t1");
    expect(firstPromptWaits("t1")).toBe(false);
    stashFirstPrompt("t1", "one", true);
    stashFirstPrompt("t1", "one");
    expect(firstPromptWaits("t1")).toBe(false);
  });
  it("is per terminal id", () => {
    stashFirstPrompt("t1", "one");
    stashFirstPrompt("t2", "two");
    expect(takeFirstPrompt("t2")).toBe("two");
    expect(takeFirstPrompt("t1")).toBe("one");
    expect(takeFirstPrompt("t3")).toBeUndefined();
  });
});
