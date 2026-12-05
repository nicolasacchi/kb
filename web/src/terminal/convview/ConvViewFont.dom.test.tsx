// @vitest-environment jsdom
// CVLOOK - the view reads the terminal's real font size from the sibling host's live xterm.

import { afterEach, describe, expect, it } from "vitest";
import { readTermFontPx } from "./convTheme";

function pane(host: unknown): HTMLElement {
  const p = document.createElement("div");
  const h = document.createElement("div");
  h.setAttribute("data-kb-term", "");
  (h as unknown as { __kbTerm?: unknown }).__kbTerm = host;
  const v = document.createElement("div");
  p.append(h, v);
  document.body.append(p);
  return v;
}

afterEach(() => {
  document.body.innerHTML = "";
});

describe("readTermFontPx", () => {
  it("returns the live xterm's fontSize (desktop fit and the phone's pinch step both set it)", () => {
    expect(readTermFontPx(pane({ options: { fontSize: 15 } }))).toBe(15);
  });

  it("reads the phone viewport's published font attribute", () => {
    const p = document.createElement("div");
    const vp = document.createElement("div");
    vp.setAttribute("data-kb-term-viewport", "");
    vp.setAttribute("data-kb-term-font", "17");
    const conv = document.createElement("div");
    const holder = document.createElement("div");
    holder.append(conv);
    p.append(vp, holder);
    document.body.append(p);
    expect(readTermFontPx(conv)).toBe(17);
  });

  it("is null when the seam holds nothing usable", () => {
    expect(readTermFontPx(pane(undefined))).toBeNull();
    expect(readTermFontPx(pane({ options: { fontSize: 0 } }))).toBeNull();
  });
});
