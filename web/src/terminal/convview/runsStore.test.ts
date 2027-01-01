// @vitest-environment jsdom
// RUNS - the list of a terminal's runs on the page: a list asked for before a change does not undo it,
// a run started again takes the place of the old one, and the lookup asks once.

import { afterEach, describe, expect, it, vi } from "vitest";
import type { TermRun } from "../../api/generated/TermRun";
import type { TermRunStart } from "../../api/generated/TermRunStart";
import { __resetRunsStores, runsStore } from "./runsStore";

const START: TermRunStart = { block: "b1", shell: "sh", script: false, steps: ["ls"], cols: 80, rows: 10, look: null };
const mk = (run: string, state: TermRun["state"]): TermRun => ({
  run, term: "t1", block: "b1", shell: "sh", script: false, cwd: "/work", steps: [], state,
  go_on: null, password: false, still_running: false, started_at: 1, ended_at: null,
});

type Call = { path: string; method: string; body: unknown; answer(body: unknown): void };
let calls: Call[] = [];
function daemon(): void {
  calls = [];
  vi.stubGlobal("fetch", (input: string, init?: { method?: string; body?: string }) =>
    new Promise((resolve) => {
      calls.push({ path: input.split("/t1/runs")[1], method: init?.method ?? "GET", body: init?.body === undefined ? undefined : JSON.parse(init.body), answer: (b) => resolve(new Response(JSON.stringify(b))) });
    }),
  );
}
const flush = (): Promise<void> => new Promise((r) => setTimeout(r, 0));

afterEach(() => {
  __resetRunsStores();
  vi.unstubAllGlobals();
});

describe("runsStore", () => {
  it("a list that was asked for before a start does not take the new run away", async () => {
    daemon();
    const s = runsStore("t1");
    const leave = s.subscribe(() => undefined);
    const started = s.start(START);
    calls[1].answer(mk("r1", "running"));
    await started;
    calls[0].answer({ runs: [], elsewhere: [] });
    await flush();
    expect(s.getState().runs.map((r) => r.run)).toEqual(["r1"]);
    // And it asks again at once.
    expect(calls.filter((c) => c.method === "GET")).toHaveLength(2);
    leave();
  });

  it("started again closes the run it follows, not one that is at work", async () => {
    daemon();
    const s = runsStore("t1");
    const leave = s.subscribe(() => undefined);
    calls[0].answer({ runs: [mk("old", "failed"), mk("live", "running")], elsewhere: [] });
    await flush();
    const started = s.start(START);
    calls[1].answer(mk("new", "running"));
    await started;
    await flush();
    expect(calls.slice(2).map((c) => c.path)).toEqual(["/old/close"]);
    calls[2].answer({ closed: true });
    await flush();
    expect(s.getState().runs.map((r) => r.run)).toEqual(["live", "new"]);
    leave();
  });

  it("names of several blocks are one question, and a known name is not asked again", async () => {
    daemon();
    const s = runsStore("t1");
    s.ask(["npm"]);
    s.ask(["docker", "npm"]);
    await flush();
    expect(calls.map((c) => [c.path, c.body])).toEqual([["/programs", { names: ["npm", "docker"] }]]);
    calls[0].answer({ found: [true, false] });
    await flush();
    expect([...s.getState().programs]).toEqual([["npm", true], ["docker", false]]);
    s.ask(["npm", "docker"]);
    await flush();
    expect(calls).toHaveLength(1);
  });
});
