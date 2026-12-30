import { describe, expect, it } from "vitest";
import type { NamedGroup } from "../../api/generated/NamedGroup";
import { mkTerm } from "../hub/switchTestKit";
import { groupNameIssue, groupOfSession, groupsToChoose, NO_GROUP, rowGroup } from "./groupPlace";

const group = (id: string, name: string, o: Partial<NamedGroup> = {}): NamedGroup => ({
  id,
  name,
  created_unix: 1,
  used_unix: 1,
  kept: false,
  heading: true,
  ...o,
});

describe("where a row stands", () => {
  it("without a group, or with one that has no name, nothing is said and it stands under its project", () => {
    expect(rowGroup(mkTerm("a"))).toBe(NO_GROUP);
    expect(rowGroup(mkTerm("a", { group: "g1" }))).toBe(NO_GROUP);
  });
  it("the only terminal of a group an agent made is in it, but not under a heading", () => {
    const g = { group: "g1", group_name: "Fonts", group_by: "command" as const, group_harness: "omp", group_at_unix: 5 };
    expect(rowGroup(mkTerm("a", g))).toMatchObject({ group: "g1", groupHarness: "omp", placeId: "g1", placeName: "Fonts" });
    expect(rowGroup(mkTerm("a", { ...g, group_alone: true }))).toMatchObject({ group: "g1", groupAlone: true, placeId: null });
  });
  it("a session's group is the one of its terminal, also of one that ended", () => {
    const ended = { ended: { resume: { resume_sid: "old" } } } as unknown as Parameters<typeof mkTerm>[1];
    const terms = [mkTerm("a"), mkTerm("b", { session_id: null, group: "g1", group_name: "Corpora", ...ended })];
    expect(groupOfSession(terms, "old")).toEqual({ id: "g1", name: "Corpora" });
    expect(groupOfSession(terms, "s-a")).toBeNull();
  });
});

describe("the groups to choose from", () => {
  it("are the open ones: the operator's by name, then those of an agent that nobody kept", () => {
    const by = { made_by: { by: "command" as const, harness: "omp" } };
    const list = [group("1", "beta"), group("2", "aaa", by), group("3", "Alpha"), group("4", "zeta", { ...by, kept: true }), group("5", "gone", { closed_unix: 9 })];
    expect(groupsToChoose(list).map((g) => g.name)).toEqual(["Alpha", "beta", "zeta", "aaa"]);
  });
});

describe("a name", () => {
  it("is letters of any script, numbers, spaces and simple signs, at most 40 characters", () => {
    for (const ok of ["Corpora", "R & D, part 2 (new)", "読書", "Caffe\u0300", "x".repeat(40)]) expect(groupNameIssue(ok), ok).toBeNull();
    for (const bad of ["x".repeat(41), "-x", "...", "a\nb", "<b>", "a\u202eb", "\ud83d\ude00"]) expect(groupNameIssue(bad), bad).not.toBeNull();
  });
});
