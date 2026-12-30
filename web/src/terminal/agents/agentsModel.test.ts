// AGENTSUI - what the panel says and in which order, on the daemon's own golden answers.
import { describe, expect, it } from "vitest";
import type { TermAgent } from "../../api/generated/TermAgent";
import { answer, FIXTURE_AS_OF as NOW } from "./agentsFixture.testutil";
import {
  agentQuiet,
  AgentOrder,
  agentStateText,
  allParts,
  clockOf,
  earlierText,
  groupAgents,
  lineParts,
  phaseText,
  rowLine,
  rowTime,
  runEndText,
  runOfTask,
  runText,
  shortModel,
  span,
  splitRuns,
  tokens,
  tryText,
  type AgentGroup,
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
  it("the daemon's clock goes on between two answers, and never back", () => {
    expect(clockOf(NOW, 1000, 6000)).toBe(NOW + 5);
    expect(clockOf(NOW, 6000, 1000)).toBe(NOW);
  });
});

describe("one row", () => {
  const line = (label: string) => rowLine(byLabel(label), NOW);
  const omp = (label: string): TermAgent => answer("omp").direct.find((a) => a.label === label)!;

  it("an open call in plain words, the same for Claude Code and for omp", () => {
    expect(line("judge-security")).toEqual({ text: "Running: git grep -n bound_tail", tail: "", warn: false });
    expect(line("explorer").text).toBe("Searching fs_tail");
    expect(rowLine(omp("Explorer"), NOW).text).toBe("Running: git status");
    const call = (name: string, target?: string): string => rowLine(mk("x", { pending: { count: 1, name, target } }), NOW).text;
    expect(["Read", "read"].map((n) => call(n, "a.rs"))).toEqual(["Reading a.rs", "Reading a.rs"]);
    expect(["Edit", "write", "MultiEdit"].map((n) => call(n, "a.rs"))).toEqual(["Changing a.rs", "Changing a.rs", "Changing a.rs"]);
    expect(call("SomeTool", "x")).toBe("Using SomeTool");
    expect(call("Read")).toBe("Using Read");
  });
  it("several open calls: the oldest, how many more, and how long from a minute on", () => {
    expect(line("judge-wire")).toEqual({ text: "Running: cargo metadata --no-deps", tail: "and 2 more for 1 min", warn: false });
  });
  it("no call open: the last one, and after a minute that there is no news", () => {
    expect(line("judge-docs")).toEqual({ text: "Last: searched kb-agents", tail: "", warn: false });
    expect(line("judge-ui")).toEqual({ text: "Last: read ConvView.tsx", tail: "\u00b7 no news for 2 min", warn: false });
    const quiet = (secs: number) => rowLine(mk("x", { last_write_unix: NOW - secs, last_tool: { name: "Bash", target: "ls" } }), NOW);
    expect(quiet(59)).toEqual({ text: "Last: ran ls", tail: "", warn: false });
    expect(quiet(60).tail).toBe("\u00b7 no news for 1 min");
    expect([599, 600].map((n) => quiet(n).warn)).toEqual([false, true]);
  });
  it("a long open call is no trouble: it says how long it runs", () => {
    const a = mk("x", { last_write_unix: NOW - 1200, pending: { count: 1, name: "Bash", target: "just ci", since_unix: NOW - 1200 } });
    expect(rowLine(a, NOW)).toEqual({ text: "Running: just ci", tail: "for 20 min", warn: false });
  });
  it("nothing yet", () => expect(rowLine(answer("capped").runs[0].agents[0], NOW)).toEqual({ text: "Starting", tail: "", warn: false }));
  it("how it ended, with its own first sentence when the daemon sends one", () => {
    expect(rowLine({ ...byLabel("facts-claude"), said: undefined }, NOW).text).toBe("Finished");
    expect(rowLine({ ...byLabel("facts-claude"), said: "Two fields differ." }, NOW)).toEqual({ text: "Two fields differ.", tail: "", warn: false });
    expect(rowLine({ ...byLabel("facts-omp"), said: undefined }, NOW)).toEqual({ text: "Stopped on a usage limit", tail: "", warn: true });
    expect(rowLine({ ...omp("Reviewer"), said: "The model did not answer." }, NOW).text).toBe("Stopped on an error: The model did not answer.");
    expect(rowLine(omp("Writer"), NOW)).toEqual({ text: "Stopped", tail: "", warn: false });
    expect(rowLine(mk("x", { state: "no-end" }), NOW).text).toBe("No end recorded");
  });
  it("the time: since the start while it runs, else how long it took; not known is empty and never 0", () => {
    expect(rowTime(byLabel("judge-security"), NOW + 60)).toBe("11 min");
    expect(rowTime(byLabel("facts-omp"), NOW + 60)).toBe("9 min");
    expect(rowTime(mk("x"), NOW)).toBe("");
  });
});

describe("the head and the quiet line of one agent", () => {
  it("says how it stands", () => {
    expect(agentStateText(byLabel("judge-security"), NOW)).toBe("Running for 10 min");
    expect(agentStateText(byLabel("facts-claude"), NOW)).toBe("Finished, took 3 min");
    expect(agentStateText(byLabel("facts-omp"), NOW)).toBe("Failed after 9 min");
    expect(agentStateText(mk("x", { state: "no-end" }), NOW)).toBe("No end recorded");
  });
  it("the size of a context is not called tokens written, and what is not known is left out", () => {
    expect(agentQuiet({ ...byLabel("judge-security"), agent_type: "general-purpose" }, NOW)).toEqual(["general-purpose", "opus", "10 min", "6.6k tokens written"]);
    expect(agentQuiet(answer("workflow-completed").runs[0].agents[0], NOW)).toEqual(["sonnet", "9 min", "context 141k at the end"]);
    expect(agentQuiet(mk("x"), NOW)).toEqual([]);
  });
});

describe("the line", () => {
  const said = (name: string, now = NOW): string[] => lineParts(answer(name), now).map((p) => p.text);
  it("counts what goes on now, what failed right after what runs; a usage limit is a failure", () => {
    expect(said("workflow-open")).toEqual(["5 running", "1 failed", "2 finished"]);
  });
  it("an agent that ended long ago is not in it", () => {
    expect(said("direct")).toEqual(["1 running", "1 finished"]);
  });
  it("goes ten minutes after the last end; the line that stays then counts them all", () => {
    const done = answer("workflow-completed");
    const end = done.runs[0].ended_unix!;
    expect(said("workflow-completed", end + 599)).toEqual(["2 failed", "3 finished"]);
    expect(said("workflow-completed", end + 600)).toEqual([]);
    expect(allParts(done).map((p) => p.text)).toEqual(["2 failed", "5 finished"]);
  });
  it("no agents, no line", () => expect(said("none")).toEqual([]));
});

describe("the list", () => {
  it("the phases in their order, with their number; running, then failed; finished apart", () => {
    const groups = groupAgents(new AgentOrder(), wave.id, wave.phases, wave.agents);
    expect(labels(groups)).toEqual([
      ["Study", ["facts-omp"], ["facts-claude", "facts-runner"]],
      ["Check", ["judge-security", "judge-ui", "judge-wire", "judge-docs"], []],
    ]);
    expect(groups.map((g) => [g.n, phaseText(g)])).toEqual([
      [1, "1 failed"],
      [2, "4 running"],
    ]);
  });

  it("a phase in which all finished says how many; agents without a phase have no number", () => {
    const [g] = groupAgents(new AgentOrder(), "r", [], [mk("a", { state: "finished" }), mk("b", { state: "finished" })]);
    expect([g.n, phaseText(g)]).toEqual([0, "2 finished"]);
    const mixed = groupAgents(new AgentOrder(), "r", ["One"], [mk("a", { phase: "One" }), mk("b", { phase: "One", state: "stopped" }), mk("c", { phase: "One", state: "finished" })]);
    expect(phaseText(mixed[0])).toBe("1 running, 1 stopped");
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

describe("open and earlier workflows", () => {
  const names = (rs: { name?: string }[]): unknown[] => rs.map((r) => r.name);
  it("the newest and every one that runs stand open, however long ago the newest ended", () => {
    const s = splitRuns(open, new Set());
    expect(names(s.runs)).toEqual(["review-wave"]);
    expect(earlierText(s.earlier)).toBe("1 earlier workflow");
    const done = splitRuns(answer("workflow-completed"), new Set());
    expect(names(done.runs)).toEqual(["review-wave"]);
    expect(earlierText(done.earlier)).toBe("2 earlier workflows");
    const running = { ...open, runs: [{ ...open.runs[1], id: "new" }, open.runs[1], open.runs[0]] };
    expect(splitRuns(running, new Set()).runs.map((r) => r.id)).toEqual(["new", open.runs[0].id]);
  });
  it("one that stood open while the list is looked at stays when a newer one begins", () => {
    const newer = { ...open, runs: [{ ...open.runs[1], id: "new" }, ...answer("workflow-completed").runs] };
    expect(splitRuns(newer, new Set([wave.id])).runs.map((r) => r.id)).toEqual(["new", wave.id]);
    expect(splitRuns(newer, new Set()).runs.map((r) => r.id)).toEqual(["new"]);
  });
  it("a workflow in words", () => {
    expect(runText(wave, NOW)).toBe("running, 14 min");
    expect(runText(answer("workflow-completed").runs[0], NOW)).toBe("2 failed, 16 min");
    expect(runText({ ...answer("workflow-completed").runs[0], counts: undefined }, NOW)).toBe("finished, 16 min");
    expect(runText(answer("workflow-killed").runs[0], NOW)).toBe("stopped, 20 min");
  });
});

describe("a workflow's line in the conversation", () => {
  const done = answer("workflow-completed");
  it("is found by the task id only", () => {
    expect(runOfTask(done, "w00000001")?.name).toBe("review-wave");
    expect(runOfTask(done, "w00000009")).toBeNull();
    // A run without a task id is not the run of a card without one.
    expect(runOfTask(done, null)).toBeNull();
    expect(runOfTask(null, "w00000001")).toBeNull();
  });
  it("a completed run says that agents failed", () => {
    expect(runEndText(done.runs[0])).toBe("completed \u00b7 2 failed \u00b7 3 finished");
    expect(runEndText(done.runs[1])).toBe("no end recorded \u00b7 2 finished");
    expect(runEndText(done.runs[2])).toBe("ended");
  });
});
