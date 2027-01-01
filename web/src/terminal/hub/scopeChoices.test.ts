// WINDOWS: what a window can be about, and who waits there.
import { describe, expect, it } from "vitest";
import type { NamedGroup } from "../../api/generated/NamedGroup";
import { placeOf, scopeOptions } from "./scopeChoices";
import { mkTerm, ordered } from "./switchTestKit";

const G = "g_0123456789ab";
const H = "g_0123456789cd";
const A = "g_0123456789ef";
const group = (id: string, name: string, kept = true): NamedGroup => ({ id, name, created_unix: 1, used_unix: 1, kept, heading: kept });
const rows = ordered([
  mkTerm("a", { cwd: "/w/shop", blocked: true, group: G, group_name: "Fonts" }),
  mkTerm("b", { cwd: "/w/shop", state: "waiting" }),
  mkTerm("c", { cwd: "/w/kb", blocked: true }),
  mkTerm("d", { cwd: "/w/over", pane_dead: true }),
  mkTerm("e", { cwd: "/w/kb", group: A, group_name: "Lone", group_alone: true }),
]);
const names = (list: { name: string; waits: string }[]): string[][] => list.map((o) => [o.name, o.waits]);

describe("scopeOptions", () => {
  const all = scopeOptions(rows, [group(H, "Empty"), group(A, "Lone", false)], { b: { asks: false, finishedUnseen: true }, a: { asks: true, finishedUnseen: true } }, new Map([["s-c", 1]]));

  it("offers everything, the named groups and the projects with a running terminal, each with who waits there", () => {
    expect(all.everything).toMatchObject({ key: "", scope: null, name: "Everything", waits: "1 needs you \u00b7 1 finished" });
    // One that an agent made for a single terminal has no heading in any list, and is none here.
    expect(names(all.groups)).toEqual([
      ["Empty", ""],
      ["Fonts", "1 needs you"],
    ]);
    // "over" has only an ended one. The question of kb is snoozed.
    expect(names(all.projects)).toEqual([
      ["kb", ""],
      ["shop", "1 needs you \u00b7 1 finished"],
    ]);
  });

  it("a terminal belongs to its group, else to its project", () => {
    const of = (id: string) => placeOf(rows.find((r) => r.term.id === id)!);
    expect(of("a")).toEqual({ scope: { group: G }, name: "Fonts" });
    expect(of("b")).toEqual({ scope: { project: "shop" }, name: "shop" });
    expect(placeOf(ordered([mkTerm("x", { stale: true, cwd: null as never })])[0])).toBeNull();
  });
});
