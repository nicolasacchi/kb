// @vitest-environment jsdom
//
// The queue of heavy jobs on the Terminals page, over a fake daemon: nothing without a queue, the line and
// its list, the two acts (Stop asks first), the mark on a terminal's row, and a host without the queue.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { TermTurn } from "../../api/generated/TermTurn";

const confirm = vi.hoisted(() => vi.fn(async (_: { title: string; body: unknown }) => true));
vi.mock("../../components/ConfirmProvider", () => ({ useConfirm: () => confirm, useConfirmOptional: () => confirm }));
const toastErr = vi.hoisted(() => vi.fn());
vi.mock("../../lib/toast", () => ({ toast: { err: toastErr, ok: vi.fn(), info: vi.fn() } }));

import { mkTerm } from "../hub/switchTestKit";
import { joinHub } from "../hub/termHub";
import { TurnMark, TurnsProvider, TurnsStrip } from "./Turns";

const NOW_S = 1_700_000_000;
const turn = (id: string, o: Partial<TermTurn> = {}): TermTurn => ({
  id,
  name: id,
  folder: "demo",
  term_id: null,
  state: "waiting",
  since_unix: NOW_S - 250,
  stopping: false,
  ...o,
});
const QUEUE = [turn("build", { state: "running", term_id: "t1" }), turn("copy", { term_id: "t2" }), turn("bench")];

let answer: () => Response;
let posts: { url: string; body: unknown }[];
let reads: number;
const json = (status: number, body: unknown): Response =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const problem = (status: number, tail: string): Response => json(status, { type: `urn:kb:errors:${tail}`, title: "No", detail: "no" });
let postAnswer: () => Response;

beforeEach(() => {
  posts = [];
  reads = 0;
  confirm.mockClear();
  confirm.mockResolvedValue(true);
  toastErr.mockClear();
  answer = () => json(200, { turns: QUEUE });
  postAnswer = () => json(200, { turns: [] });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      if (init?.method !== "POST") {
        reads += 1;
        return answer();
      }
      posts.push({ url, body: JSON.parse(String(init.body)) });
      return postAnswer();
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function mount(): void {
  const rows = joinHub([mkTerm("t1"), mkTerm("t2"), mkTerm("t3")], [], { labels: { t1: "Import job" }, pins: new Set() });
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <TurnsProvider>
          <TurnsStrip rows={rows} now={NOW_S * 1000} />
          {rows.map((r) => (
            <div key={r.term.id} data-testid={`row-${r.term.id}`}>
              <TurnMark termId={r.term.id} />
            </div>
          ))}
        </TurnsProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}
const job = (name: string): HTMLElement => {
  const hit = screen.getAllByTestId("turn").find((e) => e.textContent?.includes(name));
  if (hit === undefined) throw new Error(`no job ${name}`);
  return hit;
};
const openList = async (): Promise<void> => {
  fireEvent.click(await screen.findByTestId("turns-toggle"));
};

describe("the queue of heavy jobs", () => {
  it("is one line, and a mark with a word on each terminal that has a job", async () => {
    mount();
    expect((await screen.findByTestId("turns-line")).textContent).toBe("Heavy jobs: build (demo) runs, 4 min. 2 wait.");
    expect(screen.queryByTestId("turns-list")).toBeNull();
    expect(screen.getByTestId("row-t1").textContent).toBe("heavy job");
    expect(screen.getByTestId("row-t2").textContent).toBe("waits for its turn");
    expect(screen.getByTestId("row-t3").textContent).toBe("");
  });

  it("draws nothing without a job", async () => {
    answer = () => json(200, { turns: [] });
    mount();
    await waitFor(() => expect(reads).toBe(1));
    expect(screen.queryByTestId("turns")).toBeNull();
    expect(screen.getByTestId("row-t1").textContent).toBe("");
  });

  it("opens into the list: the terminal is a link, and only one that waits behind another may go first", async () => {
    mount();
    await openList();
    const link = within(job("build")).getByTestId("turn-terminal");
    expect(link.textContent).toBe("Import job");
    expect(link.getAttribute("href")).toBe("/terminals/t1");
    expect(within(job("bench")).queryByTestId("turn-terminal")).toBeNull();
    const first = ["build", "copy", "bench"].map((n) => within(job(n)).queryByTestId("turn-first") !== null);
    expect(first).toEqual([false, false, true]);
  });

  it("Go first sends the job's id and shows the order the host answers", async () => {
    postAnswer = () => json(200, { turns: [QUEUE[0], QUEUE[2], QUEUE[1]] });
    mount();
    await openList();
    fireEvent.click(screen.getByRole("button", { name: "Go first: bench (demo)" }));
    await waitFor(() => expect(screen.getAllByTestId("turn")[1].textContent).toContain("bench"));
    expect(posts).toEqual([{ url: "/api/terms/turns/bench", body: { act: "first" } }]);
    expect(confirm).not.toHaveBeenCalled();
    // Its button went away with what it did: the keyboard stays in the list.
    await waitFor(() => expect(document.activeElement).not.toBe(document.body));
  });

  it("Stop asks first, and sends nothing after a no", async () => {
    confirm.mockResolvedValueOnce(false);
    postAnswer = () => json(200, { turns: [{ ...QUEUE[0], stopping: true }] });
    mount();
    await openList();
    fireEvent.click(within(job("build")).getByTestId("turn-stop"));
    await waitFor(() => expect(confirm).toHaveBeenCalledOnce());
    expect(confirm.mock.calls[0]?.[0]).toMatchObject({ title: "Stop build (demo)?" });
    expect(posts).toEqual([]);
    fireEvent.click(within(job("build")).getByTestId("turn-stop"));
    await waitFor(() => expect(posts).toEqual([{ url: "/api/terms/turns/build", body: { act: "stop" } }]));
    await waitFor(() => expect(job("build").textContent).toContain("is being ended"));
    expect(within(job("build")).queryByTestId("turn-stop")).toBeNull();
  });

  it("says why nothing changed, and reads the queue again", async () => {
    postAnswer = () => problem(404, "terminal-not-found");
    mount();
    await openList();
    fireEvent.click(within(job("copy")).getByTestId("turn-stop"));
    await waitFor(() => expect(toastErr).toHaveBeenCalledWith("This job is over."));
    await waitFor(() => expect(reads).toBe(2));
  });

  it("a host without the queue is asked once and draws nothing", async () => {
    vi.useFakeTimers();
    try {
      answer = () => problem(409, "terminal-runner-too-old");
      mount();
      await vi.advanceTimersByTimeAsync(120_000);
      expect(reads).toBe(1);
      expect(screen.queryByTestId("turns")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});
