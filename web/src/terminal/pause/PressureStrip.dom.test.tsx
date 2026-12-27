// @vitest-environment jsdom
//
// The strip names the terminal the machine would stop next and the ones near their own limit, by the name the
// row has, and offers the one thing that prevents it.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { joinHub } from "../hub/termHub";
import { PressureStrip } from "./PressureStrip";

const GB = 1024 ** 3;
const MB = 1024 ** 2;
const confirm = vi.hoisted(() => vi.fn(async (_: { title: string; body: unknown }) => true));
vi.mock("../../components/ConfirmProvider", () => ({ useConfirm: () => confirm, useConfirmOptional: () => confirm }));

let memory: Record<string, unknown>;
let posts: string[];
let bodies: unknown[];
beforeEach(() => {
  posts = [];
  bodies = [];
  confirm.mockClear();
  memory = { mode: "off", state: "tight", sessions: 2, candidates: [], last_acts: [] };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      if (init?.method === "POST") {
        posts.push(String(input));
        bodies.push(JSON.parse(String(init.body)));
      }
      return new Response(JSON.stringify(String(input).endsWith("/memory") ? memory : {}), { status: 200 });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mount(live: LiveStatusRow[] = [], phone = false): void {
  const rows = joinHub([mkTerm("t1"), mkTerm("t2")], live, { labels: { t1: "Import job", t2: "Docs" }, pins: new Set() });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <PressureStrip rows={rows} phone={phone} />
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
    expect(confirm).not.toHaveBeenCalled();
    expect(bodies).toEqual([{}]);
  });

  it("one that is not saved is not called safe to pause, and pausing it asks first", async () => {
    memory.at_risk = { id: "t1", bytes: 6 * GB };
    const save = { state: "missing" as const, since: 1_700_000_000, copy: false };
    mount([mkLive("s-t1", { status: { save } })]);
    const said = (await screen.findByTestId("pause-strip-risk")).textContent;
    expect(said).toContain("Not saved since");
    expect(said).not.toContain("resume");
    fireEvent.click(screen.getByTestId("pause-strip-risk-pause"));
    await waitFor(() => expect(bodies).toEqual([{ confirm_unsaved: true }]));
    expect(confirm).toHaveBeenCalledOnce();
    expect(confirm.mock.calls[0]?.[0]).toMatchObject({ title: "Pause a session that is not saved?" });
  });

  it("names a terminal near its own limit, and nothing without one", async () => {
    memory = { ...memory, state: "calm", near_limit: [{ id: "t2", bytes: 9 * GB, limit_bytes: 10 * GB }] };
    mount();
    expect((await screen.findByTestId("pause-strip-near")).textContent).toBe("Docs uses 9 GB of the 10 GB it may use, and gets slower.");
    expect(screen.queryByTestId("pause-strip-risk")).toBeNull();
  });

  const load = (o: Record<string, unknown>) => ({
    cpu_busy: false,
    io_busy: false,
    terms: [{ id: "t1", cpu_cores: 1.8, read_bps: 45 * MB, write_bps: 0 }],
    others: [{ kind: "container", name: "postgres", cpu_cores: 0.1, read_bps: 12 * MB, write_bps: 0 }],
    ...o,
  });

  it("says who keeps the disks busy, by the name the row has, and nothing about it while the machine is calm", async () => {
    memory = { ...memory, state: "calm", load: load({ io_busy: true }) };
    mount();
    expect((await screen.findByTestId("pause-strip-load")).textContent).toBe("The disks are busy: Import job reads 45 MB/s, a container (postgres) 12 MB/s.");
    // The sentence is whole on a desktop: there is nothing to open.
    expect(screen.queryByTestId("pause-strip-toggle")).toBeNull();
    cleanup();
    memory = { ...memory, load: load({}) };
    mount();
    await screen.findByTestId("pause-strip-text");
    expect(screen.queryByTestId("pause-strip-load")).toBeNull();
  });

  it("on a phone the one line opens to the whole sentence, also with no queue", async () => {
    memory = { ...memory, state: "calm", load: load({ io_busy: true }) };
    mount([], true);
    await screen.findByTestId("pause-strip-load");
    const toggle = screen.getByTestId("pause-strip-toggle");
    expect(toggle.getAttribute("aria-label")).toBe("Show who loads the machine");
    fireEvent.click(toggle);
    expect(screen.getByTestId("pause-sheet-load").textContent).toContain("a container (postgres) 12 MB/s.");
    expect(screen.queryByTestId("pause-queue")).toBeNull();
  });
});
