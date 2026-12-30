import { describe, expect, it } from "vitest";
import { disconnectNames, groupSwitcher, stepTerm, flattenSwitcher } from "./switchModel";
import { fixtureTerms, mkTerm, ordered } from "./switchTestKit";

const ids = (rows: { term: { id: string } }[]): string[] => rows.map((r) => r.term.id);

describe("disconnectNames", () => {
  const names = (...rows: Array<[id: string, title: string, project: string]>): string[] => [
    ...disconnectNames(
      rows.map(([id, title, project]) => ({ ...ordered([mkTerm(id, { cwd: `/w/${project}` })])[0], title })),
    ).values(),
  ];

  it("is the title alone while no other open terminal has it", () => {
    expect(names(["a", "Fix the build", "p1"], ["b", "Write the notes", "p1"])).toEqual([
      "Disconnect Fix the build",
      "Disconnect Write the notes",
    ]);
  });

  it("adds the project where two share the title, and the id where they share both", () => {
    expect(names(["a", "starting…", "p1"], ["b", "starting…", "p2"])).toEqual([
      "Disconnect starting…, p1",
      "Disconnect starting…, p2",
    ]);
    expect(names(["a", "starting…", "p1"], ["b", "starting…", "p1"], ["c", "starting…", "p2"])).toEqual([
      "Disconnect starting…, p1, a",
      "Disconnect starting…, p1, b",
      "Disconnect starting…, p2",
    ]);
  });
});

describe("groupSwitcher", () => {
  const rows = ordered(fixtureTerms());

  it("splits by the open terminal's project, keeps orderHub order, needs leads", () => {
    // order: e(needs 50) a(needs 100) b(working 300) c(working 200) d(ended)
    expect(ids(rows)).toEqual(["e", "a", "b", "c", "d"]);
    const g = groupSwitcher(rows, "p1");
    expect(ids(g.thisProject)).toEqual(["a", "b"]);
    expect(ids(g.everywhere)).toEqual(["e", "c"]);
  });

  it("puts ended rows in `ended` only, whatever their project", () => {
    const g = groupSwitcher(rows, "p2");
    expect(ids(g.ended)).toEqual(["d"]);
    expect(ids([...g.thisProject, ...g.everywhere])).not.toContain("d");
    expect(ids(g.thisProject)).toEqual(["e", "c"]);
  });

  it("a terminal in a named group stands with that group, not with its project", () => {
    const g = { group: "g1", group_name: "Corpora" };
    const mixed = ordered([mkTerm("a", { cwd: "/w/p1", ...g }), mkTerm("b", { cwd: "/w/p1" }), mkTerm("c", { cwd: "/w/p2", ...g })]);
    expect(ids(flattenSwitcher(mixed, "a")).slice(0, 2).sort()).toEqual(["a", "c"]);
    expect(ids(flattenSwitcher(mixed, "b"))[0]).toBe("b");
    expect(ids(groupSwitcher(mixed, "p1").thisProject)).toEqual(["b"]);
  });

  it("a null project yields no This project group", () => {
    const g = groupSwitcher(rows, null);
    expect(g.thisProject).toEqual([]);
    expect(ids(g.everywhere)).toEqual(["e", "a", "b", "c"]);
  });

  it("moves needs rows ahead even when the input is not tier-ordered", () => {
    const shuffled = [rows[2], rows[0], rows[3], rows[1], rows[4]]; // b e c a d
    const g = groupSwitcher(shuffled, "p1");
    expect(ids(g.thisProject)).toEqual(["a", "b"]);
    expect(ids(g.everywhere)).toEqual(["e", "c"]);
  });

  describe("held terminals", () => {
    it("come first, in opening order, and leave the group they were in", () => {
      const g = groupSwitcher(rows, "p1", ["c", "b"]);
      expect(ids(g.open)).toEqual(["c", "b"]);
      expect(ids(g.thisProject)).toEqual(["a"]);
      expect(ids(g.everywhere)).toEqual(["e"]);
      expect(ids(g.ended)).toEqual(["d"]);
    });
    it("a needs-you row is not moved ahead inside Open: marks there never move by themselves", () => {
      expect(ids(groupSwitcher(rows, "p1", ["b", "a", "e"]).open)).toEqual(["b", "a", "e"]);
    });
    it("an ended one stays in Open while it is held", () => {
      const g = groupSwitcher(rows, "p1", ["d", "b"]);
      expect(ids(g.open)).toEqual(["d", "b"]);
      expect(g.ended).toEqual([]);
    });
    it("fewer than two make no group, and an id with no row does not count", () => {
      for (const held of [[], ["b"], ["b", "gone"]]) {
        const g = groupSwitcher(rows, "p1", held);
        expect(g.open).toEqual([]);
        expect(ids(g.thisProject)).toEqual(["a", "b"]);
      }
    });
  });

  it("does not mutate its input", () => {
    const copy = [...rows];
    groupSwitcher(rows, "p1");
    expect(rows).toEqual(copy);
  });
});

describe("stepTerm live", () => {
  const rows = ordered(fixtureTerms());
  // from b (p1): display order is a b | e c
  it("flattens this project then everywhere", () => {
    expect(ids(flattenSwitcher(rows, "b"))).toEqual(["a", "b", "e", "c"]);
  });
  it("steps forward and wraps", () => {
    expect(stepTerm(rows, "b", 1, "live")).toBe("e");
    expect(stepTerm(rows, "c", 1, "live")).toBe("a");
  });
  it("steps backward and wraps", () => {
    expect(stepTerm(rows, "b", -1, "live")).toBe("a");
    expect(stepTerm(rows, "a", -1, "live")).toBe("c");
  });
  it("never returns an ended row, and an ended current starts at an end", () => {
    for (const from of ["a", "b", "c", "e"]) {
      expect(stepTerm(rows, from, 1, "live")).not.toBe("d");
      expect(stepTerm(rows, from, -1, "live")).not.toBe("d");
    }
    expect(stepTerm(rows, "d", 1, "live")).not.toBe("d");
    expect(stepTerm(rows, "d", 1, "live")).not.toBeNull();
  });
  it("an unknown or null current starts at the first (next) or last (previous)", () => {
    expect(stepTerm(rows, null, 1, "live")).toBe(flattenSwitcher(rows, null)[0].term.id);
    expect(stepTerm(rows, "zz", -1, "live")).toBe("c");
  });
  it("is null for no rows and for a lone current row", () => {
    expect(stepTerm([], null, 1, "live")).toBeNull();
    expect(stepTerm(ordered([mkTerm("x")]), "x", 1, "live")).toBeNull();
    expect(stepTerm(ordered([mkTerm("x")]), "x", -1, "live")).toBeNull();
    expect(stepTerm(ordered([mkTerm("x"), mkTerm("y", { pane_dead: true })]), "x", 1, "live")).toBeNull();
  });
  it("is stable when the same rows arrive shuffled and are re-ordered", () => {
    const t = fixtureTerms();
    const again = ordered([t[3], t[1], t[4], t[0], t[2]]);
    expect(stepTerm(again, "b", 1, "live")).toBe(stepTerm(rows, "b", 1, "live"));
    expect(stepTerm(again, "a", -1, "live")).toBe(stepTerm(rows, "a", -1, "live"));
  });
});

describe("a terminal whose holder does not answer is ended, not live", () => {
  // p1 gains two stale terminals: `s` was working, `sb` was blocked (the oldest block of all).
  const rows = ordered([
    ...fixtureTerms(),
    mkTerm("s", { cwd: "/w/p1", stale: true, state: "working", started_unix: 250 }),
    mkTerm("sb", { cwd: "/w/p1", stale: true, blocked: true, started_unix: 10 }),
  ]);

  it("the hub order files it with the ended rows, after every live one", () => {
    expect(ids(rows)).toEqual(["e", "a", "b", "c", "d", "s", "sb"]);
  });

  it("groupSwitcher files it under ended, whatever its tier or project", () => {
    const g = groupSwitcher(rows, "p1");
    expect(ids(g.thisProject)).toEqual(["a", "b"]);
    expect(ids(g.everywhere)).toEqual(["e", "c"]);
    expect(ids(g.ended)).toEqual(["d", "s", "sb"]);
    expect(ids(groupSwitcher(rows, null).everywhere)).toEqual(["e", "a", "b", "c"]);
  });

  it("flattenSwitcher leaves it out of the walk, and still groups by its project when it is open", () => {
    expect(ids(flattenSwitcher(rows, "b"))).toEqual(["a", "b", "e", "c"]);
    expect(ids(flattenSwitcher(rows, "s"))).toEqual(["a", "b", "e", "c"]);
    expect(ids(flattenSwitcher(rows, null))).toEqual(["e", "a", "b", "c"]);
  });

  it("the live keys never land on it, and from it they start at an end", () => {
    const seen = new Set<string | null>();
    for (const from of ["a", "b", "e", "c"]) {
      seen.add(stepTerm(rows, from, 1, "live"));
      seen.add(stepTerm(rows, from, -1, "live"));
    }
    expect([...seen].sort()).toEqual(["a", "b", "c", "e"]);
    expect(stepTerm(rows, "s", 1, "live")).toBe("a");
    expect(stepTerm(rows, "sb", -1, "live")).toBe("c");
  });

  it("the needs keys skip one that was blocked when it stopped answering", () => {
    expect(stepTerm(rows, "b", 1, "needs")).toBe("e");
    expect(stepTerm(rows, "e", 1, "needs")).toBe("a");
    expect(stepTerm(rows, "a", 1, "needs")).toBe("e");
    expect(stepTerm(rows, "e", -1, "needs")).toBe("a");
    expect(stepTerm(rows, "sb", 1, "needs")).toBe("e");
    const onlyStale = ordered([mkTerm("x"), mkTerm("y", { stale: true, blocked: true })]);
    expect(stepTerm(onlyStale, "x", 1, "needs")).toBeNull();
  });

  it("a lone live row beside it has nowhere to go", () => {
    const two = ordered([mkTerm("x"), mkTerm("y", { stale: true, state: "working" })]);
    expect(stepTerm(two, "x", 1, "live")).toBeNull();
    expect(stepTerm(two, "x", -1, "live")).toBeNull();
    expect(stepTerm(two, "y", 1, "live")).toBe("x");
  });
});

describe("stepTerm needs", () => {
  const rows = ordered(fixtureTerms()); // needs order: e (50), a (100)
  it("from a row that does not need you jumps to the oldest needs row", () => {
    expect(stepTerm(rows, "b", 1, "needs")).toBe("e");
    expect(stepTerm(rows, "c", -1, "needs")).toBe("e");
    expect(stepTerm(rows, null, 1, "needs")).toBe("e");
  });
  it("between needs rows steps oldest first and wraps both ways", () => {
    expect(stepTerm(rows, "e", 1, "needs")).toBe("a");
    expect(stepTerm(rows, "a", 1, "needs")).toBe("e");
    expect(stepTerm(rows, "e", -1, "needs")).toBe("a");
  });
  it("is null with no needs rows and with only the current needs row", () => {
    expect(stepTerm(ordered([mkTerm("x"), mkTerm("y")]), "x", 1, "needs")).toBeNull();
    expect(stepTerm(ordered([mkTerm("x", { blocked: true }), mkTerm("y")]), "x", 1, "needs")).toBeNull();
    expect(stepTerm(ordered([mkTerm("x", { blocked: true }), mkTerm("y")]), "y", 1, "needs")).toBe("x");
  });
});
