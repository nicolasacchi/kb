// @vitest-environment jsdom
// When the first prompt of a launch is handed to the terminal.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { LIVE_SESSIONS_KEY } from "../../lib/liveSessionsKey";
import type { TermRow } from "../../api/terms";
import { resetFirstPromptStash, stashFirstPrompt } from "../hub/firstPromptStash";
import { mkTerm } from "../hub/switchTestKit";
import { WaitingText } from "../WaitingText";
import { READY_MS, useFirstPrompt } from "./useFirstPrompt";

beforeEach(() => {
  vi.useFakeTimers();
  resetFirstPromptStash();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const visit = (row?: TermRow) => {
  const onText = vi.fn();
  const h = renderHook((p: { row?: TermRow }) => useFirstPrompt("t1", p.row, onText), { initialProps: { row } });
  return { ...h, onText, now: () => [h.result.current.text, h.result.current.waiting?.text] };
};
const later = (ms: number) => act(() => {
    vi.advanceTimersByTime(ms);
  });
const asks = mkTerm("t1", { session_id: null });
const runs = mkTerm("t1", { session_id: "s1" });

describe("the first prompt", () => {
  it("of a usual launch is there at once", () => {
    stashFirstPrompt("t1", "hi");
    const { now, onText } = visit(asks);
    expect(now()).toEqual(["hi", undefined]);
    expect(onText).toHaveBeenCalledTimes(1);
  });

  it("in a new folder waits while the tool asks whether it is trusted, and a moment longer", () => {
    stashFirstPrompt("t1", "hi", true);
    const { now, rerender, onText } = visit();
    // The question is in the terminal: that is what must be on screen.
    expect(onText).toHaveBeenCalledTimes(1);
    rerender({ row: asks });
    later(60_000);
    expect(now()).toEqual([undefined, "hi"]);
    rerender({ row: runs });
    later(READY_MS - 1);
    expect(now()).toEqual([undefined, "hi"]);
    later(1);
    expect(now()).toEqual(["hi", undefined]);
  });

  it("waits for a question that comes after the session too", () => {
    stashFirstPrompt("t1", "hi", true);
    const { now, rerender } = visit(runs);
    later(READY_MS - 1);
    rerender({ row: { ...runs, blocked: true } });
    later(READY_MS * 4);
    expect(now()).toEqual([undefined, "hi"]);
    rerender({ row: runs });
    later(READY_MS);
    expect(now()).toEqual(["hi", undefined]);
  });

  it("goes by the live row where there is one: the list may be behind", () => {
    const qc = new QueryClient();
    const say = (blocked: boolean) => void act(() => void qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "s1", blocked, state: "working" }]));
    const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
    stashFirstPrompt("t1", "hi", true);
    say(true);
    const { result } = renderHook(() => useFirstPrompt("t1", runs, vi.fn()), { wrapper });
    later(READY_MS * 4);
    expect(result.current.text).toBeUndefined();
    say(false);
    later(READY_MS);
    expect(result.current.text).toBe("hi");
  });

  it("that still waits when the page is left is there on the next visit; one that was written is not", () => {
    stashFirstPrompt("t1", "hi", true);
    visit(asks).unmount();
    const second = visit(asks);
    expect(second.now()).toEqual([undefined, "hi"]);
    act(() => second.result.current.waiting?.now());
    expect(second.now()).toEqual(["hi", undefined]);
    second.unmount();
    expect(visit(asks).now()).toEqual([undefined, undefined]);
  });
});

describe("WaitingText", () => {
  it("says that the message waits, on a live terminal only, and can write it now", () => {
    const now = vi.fn();
    const giveFocus = vi.fn();
    const at = (phase: string) => <WaitingText waiting={{ text: "plan <b>", now }} phase={phase} giveFocus={giveFocus} />;
    const { rerender } = render(at("connecting"));
    expect(screen.queryByTestId("kb-term-waiting")).toBeNull();
    rerender(at("live"));
    expect(screen.getByTestId("kb-term-waiting-text").textContent).toBe("plan <b>");
    const button = screen.getByRole("button", { name: "Write it now" });
    fireEvent.click(button);
    expect([now.mock.calls.length, giveFocus.mock.calls.length]).toEqual([1, 0]);
    // Pressed by keyboard, it gives the keyboard back to the terminal.
    button.focus();
    fireEvent.click(button);
    expect(giveFocus).toHaveBeenCalledTimes(1);
  });
});
