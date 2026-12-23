// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installMemStorage } from "./memStorage.testutil";
import { __resetErrorSink, recentClientErrors } from "./errorSink";
import { __resetSafeModeMemory, isAutoSafeMode, isSafeMode } from "./safeMode";
import {
  installWindowErrorReporting,
  markBooted,
  onCaughtError,
  onRecoverableError,
  onUncaughtError,
} from "./rootErrors";

describe("rootErrors (BPH-A1 createRoot handlers)", () => {
  const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
  beforeEach(() => {
    installMemStorage();
    __resetSafeModeMemory();
    __resetErrorSink();
    vi.stubGlobal("__KB_BUILD_SHA__", "deadbee");
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    delete window.__kbShowCrash;
    delete window.__kbBooted;
    errSpy.mockClear();
  });

  it("onUncaughtError reports, counts the crash and shows the static card", () => {
    const show = vi.fn();
    window.__kbShowCrash = show;
    onUncaughtError(new TypeError("cwd.split"), { componentStack: "\n at NotifyHost" });
    const e = recentClientErrors()[0];
    expect(e).toMatchObject({ kind: "root", label: "uncaught", message: "cwd.split", build: "deadbee" });
    expect(e.stack).toContain("NotifyHost");
    expect(show).toHaveBeenCalledWith(expect.objectContaining({ message: "cwd.split", build: "deadbee" }));
  });

  it("a second uncaught error within a minute turns safe mode on automatically", () => {
    onUncaughtError(new Error("a"));
    expect(isSafeMode()).toBe(false);
    onUncaughtError(new Error("b"));
    expect(isSafeMode()).toBe(true);
    expect(isAutoSafeMode()).toBe(true);
  });

  it("onUncaughtError survives a missing or throwing card hook", () => {
    expect(() => onUncaughtError(new Error("x"))).not.toThrow();
    window.__kbShowCrash = () => {
      throw new Error("card broke");
    };
    expect(() => onUncaughtError(new Error("y"))).not.toThrow();
  });

  it("onCaughtError labels the report with the boundary's label, route by default", () => {
    onCaughtError(new Error("a"), { errorBoundary: { props: { label: "header" } } });
    onCaughtError(new Error("b"), {});
    expect(recentClientErrors().map((e) => [e.kind, e.label])).toEqual([
      ["boundary", "header"],
      ["boundary", "route"],
    ]);
  });

  it("onRecoverableError is reported but never counted as a crash", () => {
    onRecoverableError(new Error("hydrate"));
    onRecoverableError(new Error("hydrate"));
    expect(isSafeMode()).toBe(false);
    expect(recentClientErrors()[0].label).toBe("recoverable");
  });

  it("window listeners report errors and unhandled rejections, and detach", () => {
    const off = installWindowErrorReporting();
    window.dispatchEvent(new ErrorEvent("error", { message: "late", error: new Error("late") }));
    window.dispatchEvent(Object.assign(new Event("unhandledrejection"), { reason: new Error("rej") }));
    expect(recentClientErrors().map((e) => [e.kind, e.message])).toEqual([
      ["window", "late"],
      ["unhandledrejection", "rej"],
    ]);
    off();
    // With no listener left, vitest's jsdom env reports a dispatched error as unhandled; a
    // bystander listener that cancels it keeps the test about the reporter being detached.
    const bystander = (e: Event) => e.preventDefault();
    window.addEventListener("error", bystander);
    window.dispatchEvent(new ErrorEvent("error", { message: "after", error: new Error("after"), cancelable: true }));
    window.removeEventListener("error", bystander);
    expect(recentClientErrors()).toHaveLength(2);
  });

  it("markBooted stands the guard down with the build sha", () => {
    const booted = vi.fn();
    window.__kbBooted = booted;
    markBooted();
    expect(booted).toHaveBeenCalledWith("deadbee");
  });
});
