import { describe, expect, it } from "vitest";
import { parseAbout } from "../../api/agentAbout";
import type { TermAgentGroup } from "../../api/generated/TermAgentGroup";
import type { TermAgentStepKind } from "../../api/generated/TermAgentStepKind";
import { aboutFinished } from "./about.testkit";
import { groupText, isLong, isLongValue } from "./aboutText";

const g = (kind: TermAgentStepKind, count: number, failed = 0, calls = Math.max(count, failed)): TermAgentGroup => ({ kind, count, calls, failed });
const say = (x: TermAgentGroup): string => groupText(x, [x]);

describe("what an agent did, in words", () => {
  it("the example of the wire", () => {
    const groups = parseAbout(aboutFinished())!.did!.groups;
    expect(groups.map((x) => groupText(x, groups))).toEqual([
      "Changed 3 files",
      "Ran 5 checks, 1 failed",
      "2 commits",
      "Read 12 files",
      "Looked around 31 times",
      "Ran 13 other commands",
    ]);
  });
  it("one of each", () => {
    const kinds: TermAgentStepKind[] = ["changed", "check", "commit", "pull", "read", "look", "web", "agent", "command", "other"];
    expect(kinds.map((k) => say(g(k, 1)))).toEqual([
      "Changed 1 file",
      "Ran 1 check",
      "1 commit",
      "1 pull request",
      "Read 1 file",
      "Looked around once",
      "Used the web once",
      "Started 1 agent",
      "Ran 1 command",
      "1 other step",
    ]);
  });
  it("commands are other ones only beside checks, commits or pull requests", () => {
    expect(say(g("command", 13))).toBe("Ran 13 commands");
    expect(groupText(g("command", 1), [g("command", 1), g("pull", 1)])).toBe("Ran 1 other command");
    expect(groupText(g("command", 2), [g("command", 2), g("read", 1)])).toBe("Ran 2 commands");
  });
  it("only a check says that some failed; when all failed, that it was tried", () => {
    expect(say(g("look", 31, 2))).toBe("Looked around 31 times");
    expect(["changed", "commit", "read", "pull"].map((k) => say(g(k as TermAgentStepKind, 0, 2)))).toEqual([
      "Tried to change a file",
      "Tried to commit",
      "Tried to read a file",
      "Tried to open a pull request",
    ]);
  });
  it("long is more than about twelve lines of the panel", () => {
    const one = { name: "x", label: "X", value: { kind: "number" as const, text: "1" } };
    expect(isLongValue({ kind: "list", items: Array.from({ length: 12 }, () => "x"), more: 0 })).toBe(false);
    expect(isLongValue({ kind: "list", items: Array.from({ length: 13 }, () => "x"), more: 0 })).toBe(true);
    expect(isLongValue({ kind: "list", items: ["a".repeat(600)], more: 0 })).toBe(true);
    expect(isLongValue({ kind: "records", records: Array.from({ length: 6 }, () => [one]), more: 0 })).toBe(false);
    expect(isLongValue({ kind: "records", records: Array.from({ length: 7 }, () => [one]), more: 0 })).toBe(true);
    expect(isLongValue({ kind: "record", fields: Array.from({ length: 7 }, () => one) })).toBe(true);
    expect([isLong("a".repeat(540)), isLong("a".repeat(541)), isLong("a\n".repeat(11)), isLong("a\n".repeat(12))]).toEqual([false, true, false, true]);
  });
});
