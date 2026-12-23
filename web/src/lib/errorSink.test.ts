import { afterEach, describe, expect, it, vi } from "vitest";
import {
  MAX_CLIENT_ERRORS,
  __resetErrorSink,
  addErrorSink,
  describeThrown,
  formatErrorDetails,
  recentClientErrors,
  reportClientError,
} from "./errorSink";

describe("errorSink (BPH-A1 seam)", () => {
  const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
  afterEach(() => {
    __resetErrorSink();
    errSpy.mockClear();
  });

  it("keeps a bounded ring, oldest first, and logs one console line", () => {
    for (let i = 0; i < MAX_CLIENT_ERRORS + 5; i++) {
      reportClientError({ kind: "boundary", label: "header", message: `m${i}` });
    }
    const ring = recentClientErrors();
    expect(ring).toHaveLength(MAX_CLIENT_ERRORS);
    expect(ring[0].message).toBe("m5");
    expect(ring[ring.length - 1].message).toBe(`m${MAX_CLIENT_ERRORS + 4}`);
    expect(errSpy).toHaveBeenCalledTimes(MAX_CLIENT_ERRORS + 5);
  });

  it("fills path and build, and never throws on odd input", () => {
    const e = reportClientError({ kind: "window", label: "error", message: undefined, stack: 12 });
    expect(e.message).toBe("");
    expect(e.stack).toBe("12");
    expect(e.build).toBe("unknown");
    expect(typeof e.at).toBe("number");
  });

  it("clips very long text", () => {
    const e = reportClientError({ kind: "root", label: "x", message: "a".repeat(10_000) });
    expect(e.message.length).toBeLessThan(4100);
  });

  it("fans out to extra sinks and survives a throwing one", () => {
    const seen: string[] = [];
    addErrorSink(() => {
      throw new Error("bad sink");
    });
    const off = addErrorSink((e) => seen.push(e.label));
    reportClientError({ kind: "boot", label: "one" });
    off();
    reportClientError({ kind: "boot", label: "two" });
    expect(seen).toEqual(["one"]);
  });

  it("recentClientErrors returns a copy", () => {
    reportClientError({ kind: "boot", label: "a" });
    recentClientErrors().pop();
    expect(recentClientErrors()).toHaveLength(1);
  });

  it("describeThrown handles Errors, objects and primitives", () => {
    expect(describeThrown(new TypeError("nope")).message).toBe("nope");
    expect(describeThrown({ message: "obj" }).message).toBe("obj");
    expect(describeThrown("str")).toEqual({ message: "str", stack: "" });
    expect(describeThrown(null).message).toBe("");
  });

  it("formatErrorDetails carries build, path and message", () => {
    const text = formatErrorDetails({ kind: "root", label: "shell", message: "boom", stack: "", path: "/x", build: "abc" });
    expect(text).toContain("build: abc");
    expect(text).toContain("path: /x");
    expect(text).toContain("message: boom");
  });
});
