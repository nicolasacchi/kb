import { describe, expect, it } from "vitest";
import { createOverscrollGate } from "./overscrollGate";

function gate() {
  const clock = { t: 0 };
  return { clock, g: createOverscrollGate(() => clock.t) };
}

describe("overscrollGate", () => {
  it("closes at 60 px of wheel-down from a fresh gesture at the end, not at 59", () => {
    const a = gate();
    a.g.atEnd();
    a.clock.t = 300;
    expect(a.g.wheel(59)).toBe(false);
    a.clock.t = 310;
    expect(a.g.wheel(1)).toBe(true);

    const b = gate();
    b.g.atEnd();
    b.clock.t = 300;
    expect(b.g.wheel(60)).toBe(true);
  });

  it("ignores the inertia of the gesture that reached the end", () => {
    const { clock, g } = gate();
    g.atEnd();
    clock.t = 100;
    expect(g.wheel(200)).toBe(false); // within 250 ms of reaching the end
    clock.t = 200;
    expect(g.wheel(200)).toBe(false); // still inertia: a wheel event 100 ms ago
    clock.t = 400;
    expect(g.wheel(200)).toBe(false); // 200 ms after the last input: not quiet yet
  });

  it("counts a gesture that begins after 250 ms with no wheel input", () => {
    const { clock, g } = gate();
    g.atEnd();
    clock.t = 100;
    g.wheel(200);
    clock.t = 400; // 300 ms of quiet after the inertia
    expect(g.wheel(30)).toBe(false);
    clock.t = 420;
    expect(g.wheel(30)).toBe(true);
  });

  it("a wheel up inside the gesture resets the count", () => {
    const { clock, g } = gate();
    g.atEnd();
    clock.t = 300;
    expect(g.wheel(50)).toBe(false);
    clock.t = 310;
    expect(g.wheel(-5)).toBe(false);
    clock.t = 320;
    expect(g.wheel(50)).toBe(false);
  });

  it("never closes before the list has been at its end", () => {
    const { clock, g } = gate();
    clock.t = 1000;
    expect(g.wheel(500)).toBe(false);
  });

  it("leaving the end resets", () => {
    const { clock, g } = gate();
    g.atEnd();
    clock.t = 300;
    expect(g.wheel(40)).toBe(false);
    g.reset();
    clock.t = 400;
    expect(g.wheel(500)).toBe(false);
    g.atEnd();
    clock.t = 500;
    expect(g.wheel(500)).toBe(false); // only 100 ms since the end again
    clock.t = 900;
    expect(g.wheel(60)).toBe(true);
  });
});
