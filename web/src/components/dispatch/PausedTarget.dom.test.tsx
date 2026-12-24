// @vitest-environment jsdom
//
// BPH-S3 — the dispatch board's paused-target chip, the sentence, and the two taps (design 9.5).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { DispatchAct } from "../../api/dispatch";
import { PausedTarget, pausedTargetState } from "./PausedTarget";

function act(over: Partial<DispatchAct> = {}): DispatchAct {
  return {
    seq: 1,
    id: "d-1",
    at: 1000,
    kind: "send",
    actor: { label: "claimed", kind: "session", id: "s-1", harness: "claude", strength: "claimed" },
    to: { session_id: "sid-1", term_id: "t1", harness: "claude", cwd_basename: "repo" },
    parent: null,
    depth: 0,
    root: "d-1",
    consent: "operator",
    state: "refused:target-paused",
    unconfirmed: false,
    text: "",
    body: { scrubbed: "run the tests", sha256: "0", len: 13 },
    ...over,
  };
}

let calls: Array<{ method: string; url: string }>;
beforeEach(() => {
  calls = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      calls.push({ method: init?.method ?? "GET", url: String(input) });
      return new Response("{}", { status: 404, headers: { "Content-Type": "application/json" } });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const mount = (a: DispatchAct, canAct = true) =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <PausedTarget act={a} canAct={canAct} />
    </QueryClientProvider>,
  );

describe("pausedTargetState", () => {
  it("names the three refusals and nothing else", () => {
    expect(pausedTargetState("refused:target-paused")).toBe("paused");
    expect(pausedTargetState("refused:target-pausing")).toBe("pausing");
    expect(pausedTargetState("refused:target-resuming")).toBe("resuming");
    expect(pausedTargetState("refused:unknown-target")).toBeNull();
    expect(pausedTargetState("delivered")).toBeNull();
  });
});

describe("PausedTarget", () => {
  it("shows the chip, the sentence and both taps for a paused target", () => {
    mount(act());
    expect(screen.getByTestId("dispatch-paused-chip").textContent).toBe("Paused");
    expect(screen.getByTestId("dispatch-paused").textContent).toContain("Target is paused to free memory. Resume it to deliver.");
    expect(screen.getByTestId("dispatch-resume-send").textContent).toBe("Resume and send");
    expect(screen.getByTestId("dispatch-not-now").textContent).toBe("Not now");
  });
  it("Not now hides the taps and sends nothing", () => {
    mount(act());
    fireEvent.click(screen.getByTestId("dispatch-not-now"));
    expect(screen.queryByTestId("dispatch-resume-send")).toBeNull();
    expect(screen.getByTestId("dispatch-paused-chip")).toBeTruthy();
    expect(calls.filter((c) => c.method !== "GET")).toEqual([]);
  });
  it("Resume and send starts with a resume of the target's own terminal", async () => {
    mount(act());
    fireEvent.click(screen.getByTestId("dispatch-resume-send"));
    await waitFor(() => expect(calls.length).toBeGreaterThan(0));
    // The terminal list is read first; the daemon is never asked to send before the target is live.
    expect(calls.some((c) => c.method === "POST" && c.url.endsWith("/api/dispatch"))).toBe(false);
  });
  it("a pausing or resuming target gets the chip and the words but no button", () => {
    for (const state of ["refused:target-pausing", "refused:target-resuming"]) {
      cleanup();
      mount(act({ state }));
      expect(screen.getByTestId("dispatch-paused-chip")).toBeTruthy();
      expect(screen.queryByTestId("dispatch-resume-send")).toBeNull();
    }
  });
  it("no buttons for a viewer who cannot act, an act without a body, or a non-send act", () => {
    mount(act(), false);
    expect(screen.queryByTestId("dispatch-resume-send")).toBeNull();
    cleanup();
    mount(act({ body: undefined }));
    expect(screen.queryByTestId("dispatch-resume-send")).toBeNull();
    cleanup();
    mount(act({ kind: "answer" }));
    expect(screen.queryByTestId("dispatch-resume-send")).toBeNull();
  });
  it("renders nothing for an act that is not a paused refusal", () => {
    const { container } = mount(act({ state: "delivered" }));
    expect(container.textContent).toBe("");
  });
});
