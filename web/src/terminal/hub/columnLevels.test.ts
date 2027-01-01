import { describe, expect, it } from "vitest";
import {
  COL_MAX,
  COL_MIN,
  FULL_LEVEL,
  LEVEL_BACK_PX,
  LEVEL_UP,
  REST,
  clampColumn,
  columnText,
  levelAt,
  maxColumn,
  nextRest,
  snapColumn,
} from "./columnLevels";

const every = Array.from({ length: COL_MAX - COL_MIN + 1 }, (_, i) => COL_MIN + i);

describe("levelAt", () => {
  it("a column that grows px by px shows each step from its width on", () => {
    let was = 1;
    for (const px of every) {
      was = levelAt(px, was);
      expect(was, `${px}`).toBe(LEVEL_UP.filter((up) => px >= up).length);
      expect(levelAt(px), `${px} at once`).toBe(was);
    }
    expect(was).toBe(FULL_LEVEL);
  });

  it("one that shrinks keeps a step a little longer, and has the first at the least", () => {
    let was = FULL_LEVEL;
    for (const px of [...every].reverse()) {
      was = levelAt(px, was);
      const kept = LEVEL_UP.filter((up, i) => i === 0 || px >= up - LEVEL_BACK_PX).length;
      expect(was, `${px}`).toBe(kept);
    }
    expect(was).toBe(1);
  });

  it("an edge that trembles at a limit changes the step once at most", () => {
    for (const up of LEVEL_UP.slice(1)) {
      let was = levelAt(up - 20);
      const seen = new Set<number>();
      for (let i = 0; i < 40; i += 1) seen.add((was = levelAt(up + (i % 2 ? -3 : 3), was)));
      expect(seen.size, `${up}`).toBe(1);
    }
  });

  it("the three sizes show the same step from wherever they are reached", () => {
    for (const rest of REST) {
      for (let was = 1; was <= FULL_LEVEL; was += 1) expect(levelAt(rest, was), `${rest} from ${was}`).toBe(levelAt(rest));
      for (const up of LEVEL_UP.slice(1)) if (rest > up) expect(rest - up).toBeGreaterThanOrEqual(8);
    }
    expect(REST.map((r) => levelAt(r))).toEqual([1, 4, 6]);
  });
});

describe("the widths", () => {
  it("end at two fifths of the window, and never under the small size", () => {
    expect([200, 630, 1000, 1050, 2560].map(maxColumn)).toEqual([84, 252, 400, 420, 420]);
    expect([clampColumn(3), clampColumn(150.4), clampColumn(9999), clampColumn(300, 280)]).toEqual([84, 150, 420, 280]);
  });

  it("a drag takes a size within 8 px of it", () => {
    expect([92, 93, 167, 168, 184, 185, 243, 244, 260, 261].map(snapColumn)).toEqual([84, 93, 167, 176, 176, 185, 243, 252, 252, 261]);
  });

  it("the next size is the next larger one, and after the largest the smallest", () => {
    expect([84, 85, 175, 176, 251, 252, 400].map((px) => nextRest(px))).toEqual([176, 176, 176, 252, 252, 84, 84]);
    // A window too narrow for the large one.
    expect(nextRest(176, 240)).toBe(84);
  });

  it("are said in words", () => {
    expect([84, 176, 252, 190].map(columnText)).toEqual(["84 px, small", "176 px, medium", "252 px, large", "190 px"]);
  });
});
