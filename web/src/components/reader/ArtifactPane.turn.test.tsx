// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { renderHook } from "@testing-library/react";

import { useTurnConsumed } from "./ArtifactPane";

// The probe handler's decision, as ArtifactPane runs it: jump when a target
// exists and the CURRENT iframe instance has not consumed it yet.
function probe(
  h: { isConsumed: () => boolean; mark: () => void },
  target: string | null,
): boolean {
  if (target && !h.isConsumed()) {
    h.mark();
    return true;
  }
  return false;
}

describe("useTurnConsumed (TURNEND)", () => {
  it("jumps once per iframe instance, and again after a remount", () => {
    const instance = { current: "u#0" };
    const { result } = renderHook(() => useTurnConsumed("end", instance));
    expect(probe(result.current, "ses-outcome")).toBe(true);
    // further probes inside the same instance fall through
    expect(probe(result.current, "ses-outcome")).toBe(false);
    // artifact.indexed bumps reloadNonce: a new iframe at scrollY 0
    instance.current = "u#1";
    expect(probe(result.current, "ses-outcome")).toBe(true);
    expect(probe(result.current, "ses-outcome")).toBe(false);
  });

  it("never jumps without a turn target, remount or not", () => {
    const instance = { current: "u#0" };
    const { result } = renderHook(() => useTurnConsumed(null, instance));
    expect(probe(result.current, null)).toBe(false);
    instance.current = "u#1";
    expect(probe(result.current, null)).toBe(false);
  });

  it("a changed turn re-arms the same instance", () => {
    const instance = { current: "u#0" };
    const { result, rerender } = renderHook(
      ({ t }) => useTurnConsumed(t, instance),
      { initialProps: { t: "end" } },
    );
    expect(probe(result.current, "ses-outcome")).toBe(true);
    rerender({ t: "t-0123456789ab" });
    expect(probe(result.current, "t-0123456789ab")).toBe(true);
  });
});
