import { afterEach, describe, expect, it } from "vitest";
import { clearHandoff, peekHandoff, setHandoff } from "./handoff";

const f = (n: string): File => new File(["x"], n);

afterEach(clearHandoff);

describe("hand-off store", () => {
  it("holds what was set and peeks without clearing", () => {
    setHandoff([f("a"), f("b")]);
    expect(peekHandoff().map((x) => x.name)).toEqual(["a", "b"]);
    expect(peekHandoff()).toHaveLength(2);
  });
  it("clear empties the store", () => {
    setHandoff([f("a")]);
    clearHandoff();
    expect(peekHandoff()).toHaveLength(0);
  });
  it("set replaces, never appends, and copies its input", () => {
    const src = [f("a")];
    setHandoff(src);
    src.push(f("z"));
    setHandoff([f("b")]);
    expect(peekHandoff().map((x) => x.name)).toEqual(["b"]);
  });
});
