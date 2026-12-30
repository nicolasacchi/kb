import { describe, expect, it } from "vitest";
import { RENDERER_CHIP, statusChips, withRendererChip } from "./statusChips";

describe("statusChips", () => {
  it("maps every field to a chip in the fixed order", () => {
    const chips = statusChips({
      branch: "main",
      permission_mode: "plan",
      cost_usd: 1.5,
      context_pct: 41.6,
      model: "opus",
    });
    expect(chips.map((c) => [c.id, c.label])).toEqual([
      ["model", "opus"],
      ["context", "ctx 42%"],
      ["cost", "$1.50"],
      ["mode", "plan"],
      ["branch", "main"],
    ]);
  });

  it("leads with the warning that the session is not saved, and only then", () => {
    const chips = statusChips({ model: "opus", branch: "main", save: { state: "behind", copy: true } });
    expect(chips.map((c) => [c.id, c.label])).toEqual([
      ["save", "Not saved"],
      ["model", "opus"],
      ["branch", "main"],
    ]);
    expect(chips[0]!.title).toContain("kb keeps a copy");
    expect(statusChips({ model: "opus", save: { state: "saved", copy: false } }).map((c) => c.id)).toEqual(["model"]);
  });

  it("absent or undefined status yields no chips", () => {
    expect(statusChips(undefined)).toEqual([]);
    expect(statusChips(null)).toEqual([]);
    expect(statusChips({})).toEqual([]);
  });

  it("omits the cost chip unless the cost is reported (zero is reported)", () => {
    expect(statusChips({ model: "m" }).some((c) => c.id === "cost")).toBe(false);
    expect(statusChips({ cost_usd: 0 }).map((c) => c.label)).toEqual(["$0.00"]);
  });

  it("omits default and other permission modes, labels the three that matter", () => {
    expect(statusChips({ permission_mode: "default" })).toEqual([]);
    expect(statusChips({ permission_mode: "other" })).toEqual([]);
    expect(statusChips({ permission_mode: "accept" })[0]?.label).toBe("accept");
    expect(statusChips({ permission_mode: "bypass" })[0]?.label).toBe("bypass");
  });

  it("every chip title names its source and its freshness", () => {
    for (const c of statusChips({ model: "m", context_pct: 1, cost_usd: 1, permission_mode: "plan", branch: "b" })) {
      expect(c.title).toContain("reported by the harness hook");
      expect(c.title).toContain("polled every 10 s");
    }
  });

  // The values below are what a documented statusLine payload can carry early in
  // a session (null) or what a broken producer could send; none may render.
  it("degrades every unusable value to an absent chip, never 0 / NaN / a guess", () => {
    const bad = [null, undefined, "41", "NaN", Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, {}, [], true];
    for (const v of bad) {
      const info = { context_pct: v, cost_usd: v } as unknown as Parameters<typeof statusChips>[0];
      expect(statusChips(info), String(v)).toEqual([]);
    }
    expect(statusChips({ context_pct: -1 })).toEqual([]);
    expect(statusChips({ context_pct: 101 })).toEqual([]);
    expect(statusChips({ cost_usd: -0.01 })).toEqual([]);
  });

  it("keeps a real 0 for context and cost", () => {
    expect(statusChips({ context_pct: 0, cost_usd: 0 }).map((c) => c.label)).toEqual(["ctx 0%", "$0.00"]);
  });

  it("an empty or non-string model, an empty branch and an unknown mode give no chip", () => {
    const info = { model: "", branch: "", permission_mode: "banana" } as unknown as Parameters<typeof statusChips>[0];
    expect(statusChips(info)).toEqual([]);
    expect(statusChips({ model: 5 } as unknown as Parameters<typeof statusChips>[0])).toEqual([]);
  });

  it("a status shaped like the documented payload's derived fields renders exactly those chips", () => {
    // context_window.used_percentage 8, cost.total_cost_usd 0.01234 as the tee sends them.
    expect(statusChips({ model: "Synthetic 1", context_pct: 8, cost_usd: 0.01 }).map((c) => c.label)).toEqual([
      "Synthetic 1",
      "ctx 8%",
      "$0.01",
    ]);
  });

  it("keeps markup in a model name as plain text", () => {
    const [chip] = statusChips({ model: "<b>x</b>" });
    expect(chip?.label).toBe("<b>x</b>");
  });
});

describe("withRendererChip (FSR2)", () => {
  it("a classic terminal gets exactly the chips it had (same array, no chip)", () => {
    const chips = statusChips({ model: "opus" });
    expect(withRendererChip(chips, undefined, "claude")).toBe(chips);
  });
  it("a fullscreen terminal leads with the renderer chip and says what it gives up", () => {
    const chips = statusChips({ model: "opus", branch: "main" });
    const out = withRendererChip(chips, "fullscreen", "claude");
    expect(out.map((c) => c.id)).toEqual(["renderer", "model", "branch"]);
    expect(out[0]).toBe(RENDERER_CHIP);
    expect(RENDERER_CHIP.label).toBe("Own screen");
    expect(RENDERER_CHIP.title).toContain('started with "Full screen"');
    expect(RENDERER_CHIP.title).toContain("Conversation view");
    expect(chips.map((c) => c.id)).toEqual(["model", "branch"]);
  });
  it("a fullscreen omp's chip does not say the Conversation view is gone", () => {
    const [chip] = withRendererChip([], "fullscreen", "omp");
    expect(chip?.id).toBe("renderer");
    expect(chip?.title).toContain("The Conversation view has all of it.");
    expect(chip?.title).not.toContain("not available");
  });
});
