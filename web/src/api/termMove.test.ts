import { describe, expect, it } from "vitest";
import { decodeTermMove } from "./termMove";

describe("decodeTermMove", () => {
  it("keeps what it knows", () => {
    expect(decodeTermMove({ state: "ready", seen: "m1" })).toMatchObject({ state: "ready", seen: "m1" });
    expect(decodeTermMove({ state: "moving", no: 4 })).toMatchObject({ state: "moving", no: 4 });
    const last = { no: 4, end: "moved", term: "t1" };
    expect(decodeTermMove({ state: "no", why: "not_found", last })).toMatchObject({ state: "no", why: "not_found", last });
  });

  it("never reads a word it does not know as ready or moved", () => {
    for (const raw of [null, "ready", {}, { state: "soon" }, { state: "ready" }, { state: "moving" }]) {
      expect(decodeTermMove(raw).state).toBe("no");
    }
    expect(decodeTermMove({ state: "no", last: { no: 1, end: "flown" } }).last?.end).toBe("unsure");
    expect(decodeTermMove({ state: "no", last: { no: 1, end: "moved" } }).last?.end).toBe("unsure");
    expect(decodeTermMove({ state: "no", last: { end: "moved", term: "t1" } }).last).toBeUndefined();
  });
});
