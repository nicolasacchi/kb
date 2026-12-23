import { afterEach, describe, expect, it } from "vitest";
import { __resetDegradedHosts, clearDegradedHost, peekDegradedHosts, reportDegradedHost } from "./degradedHosts";

describe("degradedHosts store (BPH-A1)", () => {
  afterEach(() => __resetDegradedHosts());

  it("records one line per label and refreshes instead of piling up", () => {
    expect(reportDegradedHost("notify", new TypeError("cwd.split"))).toBe(true);
    expect(reportDegradedHost("notify", new TypeError("cwd.split"))).toBe(false);
    reportDegradedHost("notify", new Error("other"));
    expect(peekDegradedHosts()).toEqual(["notify stopped: other (reload)"]);
  });

  it("holds several labels and clears one", () => {
    reportDegradedHost("header", new Error("a"));
    reportDegradedHost("tab-bar", "b");
    expect(peekDegradedHosts()).toHaveLength(2);
    clearDegradedHost("header");
    expect(peekDegradedHosts()).toEqual(["tab-bar stopped: b (reload)"]);
    clearDegradedHost("missing");
    expect(peekDegradedHosts()).toHaveLength(1);
  });

  it("the snapshot is stable between changes", () => {
    reportDegradedHost("x", "y");
    expect(peekDegradedHosts()).toBe(peekDegradedHosts());
  });

  it("clips a very long message", () => {
    reportDegradedHost("x", "z".repeat(1000));
    expect(peekDegradedHosts()[0].length).toBeLessThan(220);
  });
});
