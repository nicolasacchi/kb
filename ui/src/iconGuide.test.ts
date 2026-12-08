import { describe, expect, it } from "vitest";
import { VERB_TEXT, iconGuide } from "./iconGuide";
import { ICON_VERBS } from "./iconVerbs";

describe("ui/iconGuide", () => {
  it("has one entry per icon the registry uses, and nothing else", () => {
    const g = iconGuide();
    expect(g.map((e) => e.icon).sort()).toEqual([...new Set(Object.values(ICON_VERBS))].sort());
    expect(new Set(g.map((e) => e.icon)).size).toBe(g.length);
  });

  it("has words for every verb and a name and meaning for every entry", () => {
    expect(Object.keys(VERB_TEXT).sort()).toEqual(Object.keys(ICON_VERBS).sort());
    for (const e of iconGuide()) {
      expect(e.name.trim(), e.icon).not.toBe("");
      expect(e.what.trim(), e.icon).not.toBe("");
    }
  });

  it("names a shared icon after every verb that shares it", () => {
    const check = iconGuide().find((e) => e.icon === "Check")!;
    for (const v of ["resolve", "save", "approve", "confirm"] as const) expect(check.name).toContain(VERB_TEXT[v].name);
  });
});
