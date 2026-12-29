// AGENTSUI - what the panel says and in which order, on the daemon's own golden answers.
import { describe, expect, it } from "vitest";
import type { TermAgent } from "../../api/generated/TermAgent";
import { answer, FIXTURE_AS_OF as NOW } from "./agentsFixture.testutil";
import {
  agentFacts,
  agentNames,
  AgentOrder,
  clockOf,
  earlierText,
  groupAgents,
  lineParts,
  runEndText,
  runOfTask,
  runText,
  shortModel,
  span,
  splitAnswer,
  stateText,
  tableRows,
  tokens,
  tryText,
  type AgentGroup,
  largeFacts,
} from "./agentsModel";

const open = answer("workflow-open");
const wave = open.runs[0];
const byLabel = (label: string): TermAgent => {
  const a = [...wave.agents, ...open.direct].find((x) => x.label === label);
  if (!a) throw new Error(`no agent ${label}`);
  return a;
};
const labels = (gs: AgentGroup[]): unknown[] => gs.map((g) => [g.title, g.rows.map((r) => r.agent.label), g.finished.map((r) => r.agent.label)]);
const mk = (id: string, over: Partial<TermAgent> = {}): TermAgent => ({ id, label: id, tries: 1, earlier_ids: [], state: "open", readable: true, ...over });

describe("the words", () => {
  it("spans", () => {
    expect([0, 40, 60, 125, 3600, 3900, 36_000, 200_000].map(span)).toEqual(["0 s", "40 s", "1 min", "2 min", "1 h", "1 h 5 min", "10 h", "2 days"]);
    expect(span(-3)).toBe("0 s");
  });
  it("tokens", () => {
    expect([310, 6600, 9_960, 141_000, 1_200_000].map(tokens)).toEqual(["310", "6.6k", "10k", "141k", "1.2M"]);
  });
  it("models", () => {
    expect(["claude-opus-5-6", "opus", "maker/model-a", "model-b"].map(shortModel)).toEqual(["opus", "opus", "model-a", "model-b"]);
  });
  it("tries", () => expect([1, 2, 3, 4].map(tryText)).toEqual(["", "second try", "third try", "try 4"]));
  it("states: a limit is told apart from an error", () => {
    expect(stateText({ state: "failed", why: "limit" })).toBe("stopped on a usage limit");
    expect(stateText({ state: "failed", why: "error" })).toBe("stopped on an error");
    expect(stateText({ state: "no-end" })).toBe("no end recorded");
  });
  it("the daemon's clock goes on between two answers, and never back", () => {
    expect(clockOf(NOW, 1000, 6000)).toBe(NOW + 5);
    expect(clockOf(NOW, 6000, 1000)).toBe(NOW);
  });
});

describe("one row", () => {
  const facts = (label: string) => agentFacts(byLabel(label), NOW, NOW);
  it("an open call, with how long it runs", () => {
    expect(facts("judge-security")).toEqual({ doing: "Bash · git grep -n bound_tail", age: "40 s", figures: ["54 calls", "6.6k tokens"] });
  });
  it("many open calls: how many, and the oldest", () => {
    expect(facts("judge-wire").doing).toBe("3 calls open · oldest Bash");
  });
  it("no call open and no write for a while: it says so and does not guess why", () => {
    expect(facts("judge-ui")).toEqual({
      doing: "no call open · last: Read ConvView.tsx",
      age: "",
      figures: ["no news for 2 min", "97 calls", "9.2k tokens"],
    });
  });
  it("a long open call is not called quiet", () => {
    const a = mk("x", { last_write_unix: NOW - 900, pending: { count: 1, name: "Bash", since_unix: NOW - 900 } });
    expect(agentFacts(a, NOW, NOW)).toEqual({ doing: "Bash", age: "15 min", figures: [] });
  });
  it("an open call's age is of the moment the files were read; an end goes on ageing", () => {
    expect(agentFacts(byLabel("judge-security"), NOW, NOW + 60).age).toBe("40 s");
    expect(agentFacts(byLabel("facts-omp"), NOW, NOW + 60).age).toBe("6 min ago");
  });
  it("a second try and a usage limit", () => {
    expect(facts("judge-docs").figures[0]).toBe("second try");
    expect(facts("facts-omp")).toEqual({ doing: "stopped on a usage limit", age: "5 min ago", figures: ["took 9 min", "40 calls", "5.2k tokens"] });
  });
  it("what is not known is left out, never 0", () => {
    expect(agentFacts(answer("capped").runs[0].agents[0], NOW, NOW)).toEqual({ doing: "running", age: "", figures: [] });
  });
  it("the size of a context is not called tokens written", () => {
    expect(agentFacts(answer("workflow-completed").runs[0].agents[0], NOW, NOW).figures).toContain("context 141k");
  });
});

describe("the line", () => {
  const said = (name: string, now = NOW): string[] => lineParts(answer(name), now).map((p) => p.text);
  it("counts what goes on now; an older run is not in it", () => {
    expect(said("workflow-open")).toEqual(["5 running", "2 finished", "1 stopped on a limit"]);
    expect(lineParts(open, NOW).map((p) => p.short)).toEqual(["5 running", "2 done", "1 on a limit"]);
  });
  it("an agent that ended long ago is not in it", () => {
    expect(said("direct")).toEqual(["1 running", "1 finished"]);
  });
  it("goes ten minutes after the last end", () => {
    const end = answer("workflow-completed").runs[0].ended_unix!;
    expect(said("workflow-completed", end + 599)).toEqual(["3 finished", "1 stopped on a limit", "1 failed"]);
    expect(said("workflow-completed", end + 600)).toEqual([]);
  });
  it("no agents, no line", () => expect(said("none")).toEqual([]));
});

describe("the list", () => {
  it("the phase that works first; running, then failed; finished apart", () => {
    expect(labels(groupAgents(new AgentOrder(), wave.id, wave.phases, wave.agents))).toEqual([
      ["Check", ["judge-security", "judge-ui", "judge-wire", "judge-docs"], []],
      ["Study", ["facts-omp"], ["facts-claude", "facts-runner"]],
    ]);
  });

  it("the order of a poll's rows changes nothing", () => {
    const order = new AgentOrder();
    const first = labels(groupAgents(order, wave.id, wave.phases, wave.agents));
    const shuffled = [...wave.agents].reverse().map((a) => ({ ...a, started_unix: undefined }));
    expect(labels(groupAgents(order, wave.id, wave.phases, shuffled))).toEqual(first);
  });

  it("a new agent goes to the end, and one that ends leaves its place", () => {
    const order = new AgentOrder();
    groupAgents(order, "r", [], [mk("a"), mk("b"), mk("c")]);
    const next = groupAgents(order, "r", [], [mk("new", { started_unix: 1 }), mk("c"), mk("b", { state: "finished" }), mk("a")]);
    expect(labels(next)).toEqual([["", ["a", "c", "new"], ["b"]]]);
  });

  it("an agent that is tried again keeps its key and its place", () => {
    const order = new AgentOrder();
    const before = groupAgents(order, "r", [], [mk("a"), mk("b")])[0].rows;
    const after = groupAgents(order, "r", [], [mk("b"), mk("a2", { tries: 2, earlier_ids: ["a"] })])[0].rows;
    expect(after.map((r) => r.key)).toEqual(before.map((r) => r.key));
    expect(after[0].agent.id).toBe("a2");
  });

  it("the same id in two runs is two agents", () => {
    const order = new AgentOrder();
    expect(order.key("r1", mk("a"))).not.toBe(order.key("r2", mk("a")));
    expect(order.key(undefined, mk("a"))).not.toBe(order.key("r1", mk("a")));
  });

  it("a row that is being read stays where it was when it was opened", () => {
    const order = new AgentOrder();
    const key = order.key("r", mk("a"));
    const g = groupAgents(order, "r", [], [mk("a", { state: "finished" }), mk("b")], { key, state: "open" });
    expect(labels(g)).toEqual([["", ["a", "b"], []]]);
  });
});

describe("now and earlier", () => {
  it("an older run and the agents that ended long ago are folded away", () => {
    const s = splitAnswer(new AgentOrder(), open, NOW);
    expect(s.runs.map((r) => r.name)).toEqual(["review-wave"]);
    expect(earlierText(s.earlierRuns)).toBe("1 earlier run · 11 agents finished");
    const d = splitAnswer(new AgentOrder(), answer("direct"), NOW);
    expect(d.direct.map((a) => a.label)).toEqual(["Map the routes", "Read one file"]);
    expect(d.earlierDirect.map((a) => a.label)).toEqual(["Check the docs", "Look for callers"]);
  });
  it("what is being read stays where it was opened", () => {
    const order = new AgentOrder();
    const done = answer("workflow-completed");
    const late = done.runs[0].ended_unix! + 5000;
    expect(splitAnswer(order, done, late).runs).toEqual([]);
    const run = done.runs[0].id;
    const key = order.key(run, done.runs[0].agents[0]);
    expect(splitAnswer(order, done, late, { key, run, place: "now" }).runs.map((r) => r.name)).toEqual(["review-wave"]);
    // The list stops sending the agents of the run once a newer one has begun.
    const newer = { ...done, runs: done.runs.map((r) => ({ ...r, agents_omitted: true, agents: [] })) };
    expect(splitAnswer(order, newer, late, { key, run, place: "now" }).runs.map((r) => r.name)).toEqual(["review-wave"]);
    // Opened in a fold of older runs, it stays in that fold.
    const older = splitAnswer(order, done, late, { key, run, place: "earlier" });
    expect(older.runs).toEqual([]);
    expect(older.earlierRuns).toHaveLength(3);
  });
  it("the same for an agent the session started itself", () => {
    const order = new AgentOrder();
    const direct = answer("direct");
    const split = (i: number, place: "now" | "earlier", now: number): string[] =>
      splitAnswer(order, direct, now, { key: order.key(undefined, direct.direct[i]), run: undefined, place }).direct.map((a) => a.label);
    expect(split(2, "earlier", NOW)).toEqual(["Map the routes", "Read one file"]);
    expect(split(1, "now", NOW + 5000)).toEqual(["Map the routes", "Read one file"]);
  });
  it("a run in words", () => {
    expect(runText(wave, NOW)).toBe("open for 14 min");
    expect(runText(answer("workflow-completed").runs[0], NOW)).toBe("completed · took 16 min · 14 min ago");
  });
  it("an agent is known by its earlier ids too", () => {
    const names = agentNames(open);
    expect(names.has("a0000000000000004")).toBe(true);
    expect(names.has("a0000000000000005")).toBe(true);
    expect(agentNames(null).size).toBe(0);
  });
});

describe("the head of an agent that is open larger", () => {
  it("says what it is, how it stands and since when, and what it does", () => {
    expect(largeFacts(byLabel("judge-security"), NOW, NOW)).toEqual({
      facts: "Check · opus · running for 10 min · 54 calls · 6.6k tokens",
      doing: "Bash · git grep -n bound_tail · 40 s",
    });
    expect(largeFacts(byLabel("facts-omp"), NOW, NOW)).toEqual({
      facts: "Study · sonnet · stopped on a usage limit 5 min ago · took 9 min · 40 calls · 5.2k tokens",
      doing: "last call: Bash ls -la",
    });
  });
  it("leaves out what is not known", () => {
    expect(largeFacts(mk("a"), NOW, NOW)).toEqual({ facts: "running", doing: "running" });
    expect(largeFacts(mk("a", { state: "no-end" }), NOW, NOW)).toEqual({ facts: "no end recorded", doing: "" });
  });
});

describe("the table of a finished workflow", () => {
  const done = answer("workflow-completed");
  it("is found by the task id only", () => {
    expect(runOfTask(done, "w00000001")?.name).toBe("review-wave");
    expect(runOfTask(done, "w00000009")).toBeNull();
    // A run without a task id is not the run of a card without one.
    expect(runOfTask(done, null)).toBeNull();
    expect(runOfTask(null, "w00000001")).toBeNull();
  });
  it("has the failures first, then the phases in order", () => {
    expect(tableRows(done.runs[0]).map((a) => a.label)).toEqual(["facts-omp", "facts-old-form", "facts-claude", "judge-docs", "judge-security"]);
  });
  it("a completed run says that agents failed", () => {
    expect(runEndText(done.runs[0])).toBe("completed · 2 failed · 3 finished");
    expect(runEndText(done.runs[1])).toBe("no end recorded · 2 finished");
    expect(runEndText(done.runs[2])).toBe("ended");
  });
});
