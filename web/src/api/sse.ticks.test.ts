// @vitest-environment jsdom
//
// The facade tells its transport whether anything in this tab reads the 1 Hz
// tick, so a tab that shows nothing of it is not woken by it.
import { beforeEach, describe, expect, it, vi } from "vitest";

const setTicks = vi.hoisted(() => vi.fn());
vi.mock("../sse/transport", () => ({
  createTransport: () => ({ mode: "shared", setDaemons: () => {}, setTicks, stop: () => {} }),
}));

import { sse } from "./sse";

describe("tick subscription", () => {
  beforeEach(() => {
    sse.stop();
    setTicks.mockClear();
    sse.start();
  });

  it("a tab with no reader opts out from the start", () => {
    expect(setTicks.mock.calls).toEqual([[false]]);
  });

  it("wants the tick from the first reader to the last", () => {
    const offA = sse.subscribeEvent("metrics.tick", () => {});
    expect(setTicks).toHaveBeenLastCalledWith(true);
    const offB = sse.subscribeEvent("metrics.tick", () => {});
    offA();
    expect(setTicks).toHaveBeenLastCalledWith(true);
    offB();
    expect(setTicks).toHaveBeenLastCalledWith(false);
  });

  it("the event log reads every kind, the tick included", () => {
    const off = sse.subscribeAll(() => {});
    expect(setTicks).toHaveBeenLastCalledWith(true);
    off();
    expect(setTicks).toHaveBeenLastCalledWith(false);
  });

  it("another kind's reader does not ask for it", () => {
    setTicks.mockClear();
    sse.subscribeEvent("note.created", () => {})();
    expect(setTicks).not.toHaveBeenCalled();
  });
});
