import { describe, expect, it } from "vitest";
import { PROV_HUES } from "@kb/ui/themes/derive";
import { ICON_NAMES, PROJECT_HUES, assignIcons, projectHue, type IconChoice, type KnownIcons } from "./projectIcons";

const NONE: KnownIcons = new Map();
const names = (n: number): string[] => Array.from({ length: n }, (_, i) => `project-${i}`);
const look = (known: KnownIcons, p: string): string => `${known.get(p)?.icon} ${projectHue(p)}`;

describe("projectHue", () => {
  it("is one of the hues every theme has, always the same for a project", () => {
    expect(PROJECT_HUES).toBe(PROV_HUES);
    const hues = names(200).map(projectHue);
    for (const h of hues) expect(h).toMatch(/^var\(--prov-hue-[0-7]\)$/);
    expect(new Set(hues).size).toBe(PROJECT_HUES);
    expect(projectHue("shop")).toBe(projectHue("shop"));
  });
});

describe("assignIcons", () => {
  it("no two projects have the same picture while there are enough of them", () => {
    const known = assignIcons(names(ICON_NAMES.length), NONE);
    expect(new Set([...known.values()].map((c) => c.icon)).size).toBe(ICON_NAMES.length);
  });

  it("with more projects than pictures, two with one picture have two colours", () => {
    const all = names(60);
    const known = assignIcons(all, NONE);
    expect(new Set(all.map((p) => look(known, p))).size).toBe(60);
  });

  it("a project keeps its picture when others come and go, in whatever order", () => {
    const before = assignIcons(["b", "a"], NONE);
    const after = assignIcons(["x", "a", "y", "b"], before);
    for (const p of ["a", "b"]) expect(after.get(p)).toBe(before.get(p));
    // One that is not in the list now has its picture still, and no new one takes it while others are free.
    const later = assignIcons(["z"], after);
    expect(later.get("a")).toBe(before.get("a"));
    expect([...after.values()].map((c) => c.icon)).not.toContain(later.get("z")?.icon);
    expect(assignIcons(["a", "b"], after)).toBe(after);
  });

  it("what the operator chose stands, and the other one gives way", () => {
    const twin = names(300).find((p) => p !== "project-0" && projectHue(p) === projectHue("project-0")) as string;
    const own: IconChoice = { icon: "star", own: true };
    const known: KnownIcons = new Map([
      [twin, { icon: "star" }],
      ["project-0", own],
    ]);
    const next = assignIcons([twin, "project-0"], known);
    expect(next.get("project-0")).toBe(own);
    expect(next.get(twin)?.icon).not.toBe("star");
  });
});
