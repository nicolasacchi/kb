import { describe, expect, it } from "vitest";
import { docsDoor, placeOf, type ProjectHere } from "./projectHere";

describe("placeOf", () => {
  it("a terminal, a conversation and a board belong to a project; no other page does", () => {
    expect(placeOf("/terminals/t-1")).toEqual({ kind: "terminal", id: "t-1" });
    expect(placeOf("/sessions/0a1b-2c")).toEqual({ kind: "session", id: "0a1b-2c" });
    expect(placeOf("/slates/garden")).toEqual({ kind: "board", id: "garden" });
    for (const other of ["/", "/terminals", "/terminals/_compare", "/sessions", "/slates", "/a/notes/x.html", "/search"]) {
      expect(placeOf(other), other).toBeNull();
    }
  });
});

describe("docsDoor", () => {
  const at: ProjectHere = {
    place: "terminal:t1",
    onPage: true,
    project: "garden",
    label: "The garden",
    corpora: ["plans", "research"],
    outside: [],
  };
  it("opens the first corpus and says where the others are", () => {
    expect(docsDoor(at, "terminal:t1")).toEqual({
      to: "/?kb=plans",
      text: "Documents of The garden",
      title: "Opens plans. The corpus menu has 1 more",
    });
    expect(docsDoor({ ...at, corpora: ["plans"] }, "terminal:t1")?.title).toBe("Opens plans");
  });
  it("is not there for another terminal or for a project without documents", () => {
    expect(docsDoor(at, "terminal:t2")).toBeNull();
    expect(docsDoor({ ...at, corpora: [] }, "terminal:t1")).toBeNull();
  });
});
