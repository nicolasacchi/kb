import { describe, expect, it } from "vitest";
import { coverageCaption } from "./convFind";
import { liveCoverage } from "./leanTurn";
import { mkTurn } from "./convTurnsFixture.testutil";
import type { Turn } from "../../api/generated/Turn";

describe("coverageCaption with live turns", () => {
  it("is today's text without live turns", () => {
    expect(coverageCaption(10, 40)).toBe("Tool output and other text (10 of 40 turns loaded)");
    expect(coverageCaption(10, 40, 0)).toBe("Tool output and other text (10 of 40 turns loaded)");
  });

  it("counts the live turns in both numbers and says so", () => {
    expect(coverageCaption(10, 40, 2)).toBe("Tool output and other text (12 of 42 turns loaded, includes 2 live turns)");
    expect(coverageCaption(40, 40, 1)).toBe("Tool output and other text (41 of 41 turns loaded, includes 1 live turn)");
  });
});

function stubbed(ordinal: number): Turn {
  return mkTurn(ordinal, {
    role: "assistant",
    items: [
      {
        item: "ToolCall",
        name: "Bash",
        kind: "other",
        headline: "run",
        input_view: { kind: "Small", pretty: "" },
        result: { preview: "p", is_error: false, raw: "", raw_truncated: true, raw_bytes: 9000 },
        unpaired: false,
        path_for_link: null,
      },
    ],
  } as unknown as Partial<Turn>);
}

describe("liveCoverage", () => {
  const plain = (n: number): Turn => mkTurn(n);

  it("counts an unreplaced stub against searchable and lists it to be read whole", () => {
    const held = [plain(0), plain(1), stubbed(2)];
    const c = liveCoverage(held, [], 3);
    expect(c.stubs).toEqual([2]);
    expect(c.searchable).toBe(2);
    expect(c.liveExtra).toBe(0);
  });

  it("does not count (or fetch) a stub that a live turn replaces", () => {
    const held = [plain(0), plain(1), stubbed(2)];
    const live = [plain(2)];
    const c = liveCoverage(held, live, 3);
    expect(c.stubs).toEqual([]);
    expect(c.searchable).toBe(3);
    expect(c.liveExtra).toBe(0);
  });

  it("counts a live-only turn in liveExtra, and a replaced stub in searchable", () => {
    // held 10 (one stub, replaced), total 40, one live turn beyond the capture.
    const held = Array.from({ length: 10 }, (_, i) => (i === 9 ? stubbed(9) : plain(i)));
    const live = [plain(9), plain(40)];
    const c = liveCoverage(held, live, 10);
    expect(c).toEqual({ stubs: [], searchable: 10, liveExtra: 1 });
    expect(coverageCaption(c.searchable, 40, c.liveExtra)).toBe(
      "Tool output and other text (11 of 41 turns loaded, includes 1 live turn)",
    );
  });
});
