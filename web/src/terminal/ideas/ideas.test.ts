import { describe, expect, it } from "vitest";
import type { ProjectIdea } from "../../api/generated/ProjectIdea";
import { ASK_FOR_IDEAS, groupIdeas, ideaOf } from "./ideas";

const idea = (id: string, project: string, created_unix: number, state: ProjectIdea["state"] = "open"): ProjectIdea => ({ id, project, title: id, created_unix, state });
const from = { cwd: "/srv/demo/", harness: "omp", session: "s-1" };
const point = (full: string) => ({ label: "A", text: full.slice(0, 20), full });

describe("groupIdeas", () => {
  it("puts the project with the newest idea first, leaves out what is done", () => {
    const groups = groupIdeas([idea("a", "one", 1), idea("b", "two", 5), idea("c", "one", 9), idea("d", "three", 20, "done"), idea("e", "two", 6, "started")]);
    expect(groups.map((g) => [g.project, g.ideas.map((i) => i.id)])).toEqual([
      ["one", ["c", "a"]],
      ["two", ["e", "b"]],
    ]);
  });
});

describe("ideaOf", () => {
  it("is the first sentence of a point, with the whole of it as the text", () => {
    expect(ideaOf(point("One search. It looks everywhere"), from)).toEqual({
      project: "demo",
      title: "One search",
      body: "One search. It looks everywhere",
      cwd: "/srv/demo/",
      by: { harness: "omp", session: "s-1" },
    });
    expect(ideaOf(point("One search"), from)?.body).toBeUndefined();
    const long = ideaOf(point("word ".repeat(60).trim()), from);
    expect(long?.title.length).toBeLessThanOrEqual(110);
    expect(long?.body).toContain("word word");
  });
  it("belongs to the project the daemon names: a working copy is no project of its own", () => {
    const copy = { ...from, cwd: "/srv/copies/fix-1", project: "demo" };
    expect(ideaOf(point("One search"), copy)).toMatchObject({ project: "demo", cwd: "/srv/copies/fix-1" });
  });
  it("is none without a folder or a text", () => {
    expect(ideaOf(point("x"), { ...from, cwd: "/" })).toBeNull();
    expect(ideaOf(point(""), from)).toBeNull();
  });
});

it("the question to an agent is one line: a line break would be an Enter", () => {
  expect(ASK_FOR_IDEAS).not.toContain("\n");
});
