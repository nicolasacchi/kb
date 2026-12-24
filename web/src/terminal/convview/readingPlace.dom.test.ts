// @vitest-environment jsdom
// The place survives a new layout: the boxes are given by hand (jsdom has none), a scale stands for the
// text size.

import { afterEach, describe, expect, it } from "vitest";
import { edgeTurns, placeDelta, readPlace } from "./readingPlace";

let scale = 1;
let scrolled = 0;

/** A list at y 100 with one block of two turns; the second has an overlaid head and three paragraphs. */
function build(): HTMLElement {
  const list = document.createElement("div");
  list.innerHTML = `
    <section data-block="a"><div data-turn="a"><p></p></div><div data-turn="b"><i class="kb-convview__turnhead"></i><p></p><p></p><p></p></div></section>`;
  document.body.append(list);
  const box = (el: Element, top: number, height: number): void => {
    el.getBoundingClientRect = () => {
      const y = 100 + top * scale - scrolled;
      return { top: y, height: height * scale, bottom: y + height * scale } as DOMRect;
    };
  };
  list.getBoundingClientRect = () => ({ top: 100, height: 300, bottom: 400 }) as DOMRect;
  const [a, b] = list.querySelectorAll("[data-turn]");
  box(a, 0, 200);
  box(a.children[0], 0, 200);
  box(b, 200, 600);
  const [head, ...ps] = b.children;
  box(head, 200, 600);
  ps.forEach((p, i) => box(p, 210 + i * 200, 180));
  return list;
}

afterEach(() => {
  document.body.innerHTML = "";
  scale = 1;
  scrolled = 0;
});

describe("the reading place", () => {
  it("names the paragraph at the edge, never the overlaid head, and holds it when the text grows", () => {
    const list = build();
    scrolled = 500; // 90 of the second paragraph's 180 px are above the edge
    const p = readPlace(list)!;
    expect(p).toEqual({ key: "b", path: [2], above: 0.5, gap: 0 });
    scale = 2;
    // The paragraph starts at 2 x 410 = 820 and half of its 360 px belongs above the edge.
    expect(placeDelta(list, p)).toBe(820 + 180 - 500);
  });

  it("keeps the distance to a paragraph that starts below the edge", () => {
    const list = build();
    scrolled = 395; // between the first paragraph (ends at 390) and the second (starts at 410)
    const p = readPlace(list)!;
    expect(p).toEqual({ key: "b", path: [2], above: 0, gap: 15 });
    expect(placeDelta(list, p)).toBe(0);
  });

  it("is null for a turn that is not in the list", () => {
    expect(placeDelta(build(), { key: "gone", path: [], above: 0, gap: 0 })).toBeNull();
  });

  it("the turns in view start with the one at the edge and end with the first one past the bottom", () => {
    const list = build();
    scrolled = 150;
    expect(edgeTurns(list)).toEqual([
      { key: "a", top: -150 },
      { key: "b", top: 50 },
    ]);
    scrolled = 200; // the first turn ends exactly at the edge
    expect(edgeTurns(list)).toEqual([{ key: "b", top: 0 }]);
    scrolled = -300; // the first turn itself starts at the bottom edge
    expect(edgeTurns(list)).toEqual([{ key: "a", top: 300 }]);
  });
});
