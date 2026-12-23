// @vitest-environment jsdom
// GSPA1 - the board re-reads the overview (and only the overview) once its own POST settles, and a refusal is
// recorded as the server's sentence. Nothing here retries.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { act, cleanup, renderHook } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { queryClient } from "../api/queryClient";
import { GuestApiError } from "../api/guest";
import { guestRefusalCaption, RESUME_HOLD_MS, useGuestActions, useResumeHold } from "./useGuestActions";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>;

function keys(spy: { mock: { calls: unknown[][] } }): string[] {
  return spy.mock.calls.map((c) => JSON.stringify((c[0] as { queryKey: unknown }).queryKey));
}

describe("useGuestActions", () => {
  it("invalidates exactly [\"guest\"] after a resolved run, never the activity feed", async () => {
    const spy = vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue(undefined);
    const { result } = renderHook(() => useGuestActions(), { wrapper });
    await act(async () => {
      await result.current.run("pause:all", async () => ({ changed: true }));
    });
    expect(keys(spy)).toEqual(['["guest"]']);
    expect(result.current.error("pause:all")).toBeNull();
    expect(result.current.busy("pause:all")).toBe(false);
  });

  it("records a refusal as the server's sentence, re-reads too, and a second run clears it", async () => {
    const spy = vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue(undefined);
    const { result } = renderHook(() => useGuestActions(), { wrapper });
    await act(async () => {
      await result.current.run("resume:abcd1234", async () => {
        throw new GuestApiError(403, "urn:kb:errors:guest-intent-required", "send the guest intent header");
      });
    });
    expect(result.current.error("resume:abcd1234")).toBe("send the guest intent header");
    expect(keys(spy)).toEqual(['["guest"]']);
    await act(async () => {
      await result.current.run("resume:abcd1234", async () => ({ changed: false }));
    });
    expect(result.current.error("resume:abcd1234")).toBeNull();
  });

  it("does not start a second copy of an action that is still in flight", async () => {
    vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue(undefined);
    const { result } = renderHook(() => useGuestActions(), { wrapper });
    let release: () => void = () => {};
    const gate = new Promise<void>((r) => {
      release = r;
    });
    const fn = vi.fn(() => gate);
    let first: Promise<void> = Promise.resolve();
    await act(async () => {
      first = result.current.run("pause:all", fn);
      await result.current.run("pause:all", fn);
    });
    expect(fn).toHaveBeenCalledTimes(1);
    expect(result.current.busy("pause:all")).toBe(true);
    await act(async () => {
      release();
      await first;
    });
    expect(result.current.busy("pause:all")).toBe(false);
  });
});

describe("a subject's pause and resume are ONE slot", () => {
  it("while a pause is in flight the resume of the same subject reads as busy and does not start", async () => {
    vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue(undefined);
    const { result } = renderHook(() => useGuestActions(), { wrapper });
    let release: () => void = () => {};
    const gate = new Promise<void>((r) => {
      release = r;
    });
    const pause = vi.fn(() => gate);
    const resume = vi.fn(async () => ({ changed: true }));
    let first: Promise<void> = Promise.resolve();
    await act(async () => {
      first = result.current.run("pause:all", pause);
      await result.current.run("resume:all", resume);
    });
    expect(resume).not.toHaveBeenCalled();
    expect(result.current.busy("resume:all")).toBe(true);
    expect(result.current.busy("pause:all")).toBe(true);
    // Another subject is its own slot.
    expect(result.current.busy("pause:abcd1234")).toBe(false);
    await act(async () => {
      release();
      await first;
    });
    expect(result.current.busy("resume:all")).toBe(false);
  });

  it("a new run on a subject clears the error of BOTH its actions", async () => {
    vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue(undefined);
    const { result } = renderHook(() => useGuestActions(), { wrapper });
    await act(async () => {
      await result.current.run("pause:abcd1234", async () => {
        throw new GuestApiError(503, "urn:kb:errors:guest-unavailable", "acts ledger: disk full");
      });
    });
    expect(result.current.error("pause:abcd1234")).toBe("acts ledger: disk full");
    // The old pause error is what a Resume card would also show until something runs.
    expect(result.current.error("resume:abcd1234")).toBe("acts ledger: disk full");
    await act(async () => {
      await result.current.run("resume:abcd1234", async () => ({ changed: true }));
    });
    expect(result.current.error("pause:abcd1234")).toBeNull();
    expect(result.current.error("resume:abcd1234")).toBeNull();
  });
});

describe("useResumeHold", () => {
  it("holds a Resume for a second after it replaced a Pause, whatever flipped it, and then lets go", () => {
    vi.useFakeTimers();
    const { result, rerender } = renderHook(({ kind }) => useResumeHold(kind), {
      initialProps: { kind: "pause" as "pause" | "resume" | "none" },
    });
    expect(result.current).toBe(false);
    rerender({ kind: "resume" });
    expect(result.current).toBe(true);
    act(() => {
      vi.advanceTimersByTime(RESUME_HOLD_MS - 50);
    });
    expect(result.current).toBe(true);
    act(() => {
      vi.advanceTimersByTime(100);
    });
    expect(result.current).toBe(false);
  });

  it("never holds a Resume that was there from the start, nor a Pause that replaced a Resume", () => {
    vi.useFakeTimers();
    const first = renderHook(() => useResumeHold("resume"));
    expect(first.result.current).toBe(false);
    const second = renderHook(({ kind }) => useResumeHold(kind), { initialProps: { kind: "resume" as "pause" | "resume" } });
    second.rerender({ kind: "pause" });
    expect(second.result.current).toBe(false);
  });
});

describe("guestRefusalCaption", () => {
  it("spells out the tier-off 404 and passes any other server sentence through", () => {
    expect(guestRefusalCaption(new GuestApiError(404, null, "404 Not Found"))).toBe("The guest tier is off on this daemon.");
    expect(guestRefusalCaption(new GuestApiError(404, "urn:kb:errors:guest-unknown-grant", "no guest grant has that id"))).toBe(
      "no guest grant has that id",
    );
    expect(guestRefusalCaption(new Error("network down"))).toBe("network down");
  });
});
