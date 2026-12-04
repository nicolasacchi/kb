import { describe, expect, it } from "vitest";
import { FakeTerm } from "./fakeTerm.testkit";
import { attachConvViewPin } from "./useConvViewPin";

describe("fake term fidelity (the spike's measured loss)", () => {
  it("a scrollToBottom made SYNCHRONOUSLY inside onScroll is lost", () => {
    const term = new FakeTerm(24, 200);
    term.onScroll(() => {
      if (term.viewportY < term.baseY) term.scrollToBottom();
    });
    term.scrollLines(-30);
    expect(term.scrollToBottomCalls).toBe(1);
    expect(term.viewportY).toBe(170); // the outer scroll overwrote the nested one
  });

  it("the same call outside a handler sticks", () => {
    const term = new FakeTerm(24, 200);
    term.scrollLines(-30);
    term.scrollToBottom();
    expect(term.viewportY).toBe(200);
  });
});

describe("attachConvViewPin", () => {
  it("re-pins in a microtask, never synchronously", async () => {
    const term = new FakeTerm(24, 200);
    attachConvViewPin(term);
    term.scrollLines(-30);
    expect(term.viewportY).toBe(170); // nothing synchronous
    expect(term.scrollToBottomCalls).toBe(0);
    await Promise.resolve();
    expect(term.viewportY).toBe(200);
    expect(term.scrollToBottomCalls).toBe(1);
  });

  it("does not loop: the re-pin's own scroll lands at the bottom and schedules nothing", async () => {
    const term = new FakeTerm(24, 200);
    let fired = 0;
    term.onScroll(() => (fired += 1));
    attachConvViewPin(term);
    term.scrollLines(-30);
    await Promise.resolve();
    await Promise.resolve();
    expect(fired).toBe(2); // the user's scroll and the re-pin, nothing more
    expect(term.scrollToBottomCalls).toBe(1);
  });

  it("collapses stacked scrolls into one re-pin", async () => {
    const term = new FakeTerm(24, 200);
    attachConvViewPin(term);
    term.scrollLines(-10);
    term.scrollLines(-10);
    term.scrollLines(-10);
    await Promise.resolve();
    expect(term.viewportY).toBe(200);
    expect(term.scrollToBottomCalls).toBe(1);
  });

  it("runs the re-pin inside the programmatic wrapper", async () => {
    const term = new FakeTerm(24, 200);
    let wrapped = 0;
    attachConvViewPin(term, (fn) => {
      wrapped += 1;
      fn();
    });
    term.scrollLines(-30);
    await Promise.resolve();
    expect(wrapped).toBe(1);
  });

  it("holds the pin while output arrives scrolled up", async () => {
    const term = new FakeTerm(24, 200);
    attachConvViewPin(term);
    term.scrollLines(-30);
    await Promise.resolve();
    term.output(5);
    expect(term.viewportY).toBe(term.baseY);
  });

  it("does nothing when the user is already back at the bottom by the time the microtask runs", async () => {
    const term = new FakeTerm(24, 200);
    attachConvViewPin(term);
    term.scrollLines(-30);
    term.scrollToBottom();
    const before = term.scrollToBottomCalls;
    await Promise.resolve();
    expect(term.scrollToBottomCalls).toBe(before);
  });

  it("disposing unsubscribes and cancels a scheduled re-pin", async () => {
    const term = new FakeTerm(24, 200);
    const dispose = attachConvViewPin(term);
    term.scrollLines(-30);
    dispose();
    await Promise.resolve();
    expect(term.viewportY).toBe(170);
    expect(term.listeners.size).toBe(0);
    term.scrollLines(-5);
    await Promise.resolve();
    expect(term.scrollToBottomCalls).toBe(0);
  });
});
