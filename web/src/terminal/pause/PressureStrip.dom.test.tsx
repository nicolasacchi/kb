// @vitest-environment jsdom
//
// The strip names the terminal the machine would stop next and the ones near their own limit, by the name the
// row has, and offers the one thing that prevents it.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { mkTerm } from "../hub/switchTestKit";
import { joinHub } from "../hub/termHub";
import { PressureStrip } from "./PressureStrip";

const GB = 1024 ** 3;
vi.mock("../../components/ConfirmProvider", () => ({ useConfirm: () => async () => true, useConfirmOptional: () => async () => true }));

let memory: Record<string, unknown>;
let posts: string[];
beforeEach(() => {
  posts = [];
  memory = { mode: "off", state: "tight", sessions: 2, candidates: [], last_acts: [] };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      if (init?.method === "POST") posts.push(String(input));
      return new Response(JSON.stringify(String(input).endsWith("/memory") ? memory : {}), { status: 200 });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mount(): void {
  const rows = joinHub([mkTerm("t1"), mkTerm("t2")], [], { labels: { t1: "Import job", t2: "Docs" }, pins: new Set() });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PressureStrip rows={rows} phone={false} />
    </QueryClientProvider>,
  );
}

describe("PressureStrip", () => {
  it("names the terminal the machine would stop, and pauses it on request", async () => {
    memory.at_risk = { id: "t1", bytes: 6 * GB };
    mount();
    expect((await screen.findByTestId("pause-strip-risk")).textContent).toContain("The machine may stop Import job, which holds 6 GB.");
    fireEvent.click(screen.getByTestId("pause-strip-risk-pause"));
    await waitFor(() => expect(posts.some((u) => u.endsWith("/api/terms/t1/pause"))).toBe(true));
  });

  it("names a terminal near its own limit, and nothing without one", async () => {
    memory = { ...memory, state: "calm", near_limit: [{ id: "t2", bytes: 9 * GB, limit_bytes: 10 * GB }] };
    mount();
    expect((await screen.findByTestId("pause-strip-near")).textContent).toBe("Docs uses 9 GB of the 10 GB it may use, and gets slower.");
    expect(screen.queryByTestId("pause-strip-risk")).toBeNull();
  });
});
