// What the list says a program was told, and which of two words is the newer one.

import { beforeEach, describe, expect, it, vi } from "vitest";
import { beginLookRead, expectLook, publishLooks, resetToldLookForTest, settleLook, subscribeLooks, takesLook, toldLook, type LookRow } from "./toldLook";

const row = (id: string, o: Partial<LookRow> = {}): LookRow => ({ id, stale: false, ...o });
const read = (rows: LookRow[], can = true): void => publishLooks(beginLookRead(), can, rows);

beforeEach(resetToldLookForTest);

describe("the list", () => {
  it("says the look of each terminal; one that never got a look is dark and follows nothing", () => {
    read([row("a", { look: "light", look_follows: true }), row("b", { look: "light" }), row("c")]);
    expect(toldLook("a")).toMatchObject({ look: "light", follows: true });
    expect(toldLook("b")).toMatchObject({ look: "light", follows: false });
    expect(toldLook("c")).toMatchObject({ look: "dark", follows: false });
    expect(toldLook("d")).toBeNull();
  });

  it("an older runner says nothing of any terminal, and raises nothing", () => {
    const seen = vi.fn();
    const off = subscribeLooks(seen);
    read([row("a"), row("b")], false);
    off();
    expect(takesLook()).toBe(false);
    expect(toldLook("a")).toBeNull();
    expect(seen).not.toHaveBeenCalled();
  });

  it("a row with a look is as good as the capability, whose own question can fail", () => {
    read([row("a", { look: "light" }), row("b")], false);
    expect(takesLook()).toBe(true);
    expect(toldLook("b")?.look).toBe("dark");
  });

  it("one read without the capability forgets nothing; a second one is an older runner", () => {
    read([row("a")]);
    const seen = vi.fn();
    const off = subscribeLooks(seen);
    read([row("a")], false);
    expect(takesLook()).toBe(true);
    expect(toldLook("a")?.look).toBe("dark");
    // One good read between them starts the count again.
    read([row("a")]);
    read([row("a")], false);
    expect(toldLook("a")?.look).toBe("dark");
    expect(seen).not.toHaveBeenCalled();
    read([row("a")], false);
    off();
    expect(takesLook()).toBe(false);
    expect(toldLook("a")).toBeNull();
  });

  it("one that missed a probe keeps its word; one that ended or left has none", () => {
    read([row("a", { look: "light" }), row("b", { look: "light" }), row("c", { look: "light" })]);
    read([row("a", { stale: true }), row("b", { ended: {} })]);
    expect(toldLook("a")?.look).toBe("light");
    expect(toldLook("b")).toBeNull();
    expect(toldLook("c")).toBeNull();
  });

  it("is told on once for a change, and not for the same list again", () => {
    const seen = vi.fn();
    const off = subscribeLooks(seen);
    read([row("a", { look: "light" })]);
    read([row("a", { look: "light" })]);
    expect(seen).toHaveBeenCalledTimes(1);
    read([row("a", { look: "dark" })]);
    expect(seen).toHaveBeenCalledTimes(2);
    off();
  });
});

describe("a change from here", () => {
  it("is drawn at once, and no read that began before its answer takes it back", () => {
    read([row("a", { look: "dark", look_follows: true })]);
    const before = beginLookRead();
    expectLook("a", "light");
    publishLooks(before, true, [row("a", { look: "dark", look_follows: true })]);
    read([row("a", { look: "dark", look_follows: true })]);
    expect(toldLook("a")?.look).toBe("light");
    const between = beginLookRead();
    settleLook("a", "light");
    publishLooks(between, true, [row("a", { look: "dark", look_follows: true })]);
    expect(toldLook("a")?.look).toBe("light");
    // Another device changed it since.
    read([row("a", { look: "dark", look_follows: true })]);
    expect(toldLook("a")?.look).toBe("dark");
  });

  it("of a terminal nobody knows is nothing", () => {
    read([]);
    expectLook("a", "light");
    settleLook("a", "light");
    expect(toldLook("a")).toBeNull();
  });
});
