// @vitest-environment jsdom
// AGENTVIEW - one agent at a glance: what it was asked, what it did, what it does or gave back, in every state it can
// be in, and what stands there when something is not known. The daemon is a fetch stub that serves the wire's examples.

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// The artifact host suffix is fixed so no identity read happens.
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof ArtifactHost>()),
  useArtifactHostSuffix: () => ".artifacts.example.test",
}));

import type { TermAgent } from "../../api/generated/TermAgent";
import type * as ArtifactHost from "../../hooks/useArtifactHost";
import { agentAboutKey } from "../../hooks/useAgentAbout";
import { tellQuotePlace } from "../quote/quotePlace";
import { aboutAtWork, aboutFinished, aboutLimit, askedWhole, stepsOfChecks, type Wire } from "./about.testkit";
import { AgentGlance } from "./AgentGlance";
import { FIXTURE_AS_OF as NOW, FIXTURE_SID as SID, answer, stubAgents } from "./agentsFixture.testutil";
import type { AgentRow } from "./agentsModel";
import { resetAgentsTab } from "./agentsTab";

const TERM = "t1";
const RUN = "wf_00000001-aaa";
const list = answer("workflow-open");
const rowOf = (label: string, over: Partial<TermAgent> = {}): AgentRow => {
  const run = list.runs[0].agents.find((a) => a.label === label);
  const agent = run ?? list.direct.find((a) => a.label === label);
  if (!agent) throw new Error(`no agent ${label}`);
  return { key: `key ${label}`, run: run ? RUN : undefined, agent: { ...agent, ...over } };
};
const DONE = "facts-claude";
const WORKS = "explorer";
const LIMIT = "facts-omp";

const onAgent = vi.fn();
const onQuoted = vi.fn();
function mount(row: AgentRow, o: { phone?: boolean; harness?: string } = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const tree = (r: AgentRow) => (
    <QueryClientProvider client={qc}>
      <AgentGlance
        where={{ termId: TERM, sid: SID, phone: o.phone ?? false, skin: true, harness: o.harness ?? "claude" }}
        row={r}
        asOf={NOW}
        now={NOW}
        labelOf={(id) => `the one called ${id}`}
        elsewhere="Open large shows all it said and did."
        onAgent={onAgent}
        onQuoted={onQuoted}
      />
    </QueryClientProvider>
  );
  const r = render(tree(row));
  const again = async (): Promise<void> => {
    await act(async () => {
      await qc.refetchQueries({ queryKey: agentAboutKey({ termId: TERM, sid: SID, run: row.run, agent: row.agent.id }), exact: true });
      await new Promise((done) => setTimeout(done, 20));
    });
  };
  return { ...r, again, show: (next: AgentRow) => r.rerender(tree(next)) };
}
const text = (id: string): string => screen.getByTestId(id).textContent ?? "";
const open = (id: string): void => void fireEvent.click(screen.getByTestId(`agent-fold-${id}`));
const part = (id: string): Promise<HTMLElement> => screen.findByTestId(`agent-${id}`);

afterEach(() => {
  cleanup();
  resetAgentsTab();
  onAgent.mockClear();
  onQuoted.mockClear();
  vi.unstubAllGlobals();
});

describe("a finished agent of a workflow", () => {
  it("who it is, asked, did, gave back, and one quiet line; in this order, with everything long closed", async () => {
    stubAgents({ about: aboutFinished() });
    mount(rowOf(DONE));
    await part("gave");
    const glance = screen.getByTestId("agent-glance");
    expect([...glance.querySelectorAll("h3, h4")].map((h) => h.textContent)).toEqual([DONE, "Asked", "Did", "Gave back"]);
    expect(text("agent-state")).toBe("Finished, took 3 min");
    expect(text("agent-asked-first")).toBe("Check the wire of the new route against the docs. Report every field that differs.");
    expect(glance.textContent).not.toContain("docs/api.md");
    expect(text("agent-quiet")).toBe("sonnet \u00b7 3 min \u00b7 7.3k tokens written");
    expect([...glance.querySelectorAll("[aria-expanded]")].map((b) => b.getAttribute("aria-expanded"))).not.toContain("true");
    expect(screen.queryByTestId("agent-now")).toBeNull();
    expect(screen.queryByTestId("agent-trouble")).toBeNull();
  });

  it("what it did in plain words, each a closed line", async () => {
    stubAgents({ about: aboutFinished() });
    mount(rowOf(DONE));
    const did = await part("did");
    expect(did.textContent).toContain("73 steps");
    expect(within(did).getAllByRole("button").map((b) => b.textContent)).toEqual([
      "Changed 3 files",
      "Ran 5 checks, 1 failed",
      "2 commits",
      "Read 12 files",
      "Looked around 31 times",
      "Ran 13 other commands",
    ]);
  });

  it("the whole request, his own words to the workflow and what it works on open from closed lines", async () => {
    const d = stubAgents({ about: aboutFinished() });
    mount(rowOf(DONE));
    await part("asked");
    open("request");
    expect(text("agent-asked")).toContain("docs/api.md");
    // It was all there: nothing is asked for.
    expect(d.asked.filter((u) => u.includes("/asked"))).toEqual([]);
    open("operator");
    expect(text("agent-asked")).toContain("make the agents easier to understand");
    const after = screen.getByTestId("agent-after");
    expect(after.textContent).toBe("Works on the result of: study-wire");
    fireEvent.click(within(after).getByRole("button"));
    expect(onAgent.mock.calls).toEqual([["a0000000000000011"]]);
  });

  it("draws every kind of value of its answer in words", async () => {
    stubAgents({
      about: aboutFinished({
        gave: {
          times: 1,
          worked_on: false,
          first: "All good.",
          cut: false,
          fields: [
            { name: "summary", label: "Summary", value: { kind: "text", text: "All good." } },
            { name: "ready", label: "Ready", value: { kind: "flag", on: true } },
            { name: "count", label: "Count", value: { kind: "number", text: "42" } },
            { name: "open", label: "Open points", value: { kind: "list", items: ["one", "two"], more: 3 } },
            { name: "who", label: "Who", value: { kind: "record", fields: [{ name: "name", label: "Name", value: { kind: "text", text: "Ada" } }] } },
            { name: "left", label: "Left out", value: { kind: "empty" } },
          ],
        },
      }),
    });
    mount(rowOf(DONE));
    await part("gave");
    const fields = screen.getAllByTestId("agent-field").map((f) => f.textContent);
    expect(fields).toContain("ReadyYes");
    expect(fields).toContain("Count42");
    expect(fields).toContain("Open pointsonetwo3 more");
    expect(fields).toContain("WhoNameAda");
    expect(fields).toContain("Left outNothing");
    // The first sentence is in the answer: it is not said twice.
    expect(text("agent-gave").match(/All good\./g)).toHaveLength(1);
    expect(text("agent-gave")).not.toMatch(/[{}]|"summary"/);
  });

  it("records are a numbered list, and a first sentence that no shown field has stands over them", async () => {
    stubAgents({ about: aboutFinished() });
    mount(rowOf(DONE));
    const gave = await part("gave");
    expect(gave.querySelector("ol")?.textContent).toBe("Filesrc/route.rsLine42");
    cleanup();
    stubAgents({ about: aboutFinished({ gave: { times: 1, worked_on: false, first: "Not ready yet.", cut: false, fields: [{ name: "ready", label: "Ready", value: { kind: "flag", on: false } }] } }) });
    mount(rowOf(DONE));
    expect((await part("gave")).textContent).toContain("Not ready yet.");
  });

  it("a long answer is cut on the page until it is asked for", async () => {
    const fields = Array.from({ length: 9 }, (_, i) => ({ name: `f${i}`, label: `Field ${i}`, value: { kind: "number", text: String(i) } }));
    stubAgents({ about: aboutFinished({ gave: { times: 2, worked_on: true, first: "", cut: true, fields } }) });
    mount(rowOf(DONE));
    await part("gave");
    expect(screen.getAllByTestId("agent-field")).toHaveLength(6);
    expect(screen.getByTestId("agent-answer").hasAttribute("data-short")).toBe(true);
    fireEvent.click(screen.getByTestId("agent-answer-all"));
    expect(screen.getAllByTestId("agent-field")).toHaveLength(9);
    expect(screen.getByTestId("agent-answer").hasAttribute("data-short")).toBe(false);
    for (const says of ["The last of 2 answers.", "This is not all of it.", "It went on working after this."]) expect(text("agent-gave")).toContain(says);
  });

  it("a long list or many records in one field are cut on the page too", async () => {
    const items = Array.from({ length: 40 }, (_, i) => `problem ${i}`);
    const records = items.map((text) => [{ name: "what", label: "What", value: { kind: "text", text } }]);
    for (const value of [
      { kind: "list", items, more: 0 },
      { kind: "records", records, more: 0 },
    ]) {
      stubAgents({ about: aboutFinished({ gave: { times: 1, worked_on: false, first: "", cut: false, fields: [{ name: "problems", label: "Problems", value }] } }) });
      mount(rowOf(DONE));
      await part("gave");
      expect(screen.getByTestId("agent-answer").hasAttribute("data-short"), value.kind).toBe(true);
      // A record has fields of its own: the outer one comes first.
      expect(screen.getAllByTestId("agent-field")[0].querySelector("dd > .kb-glance__clamp"), value.kind).not.toBeNull();
      fireEvent.click(screen.getByTestId("agent-answer-all"));
      expect(screen.getByTestId("agent-answer").hasAttribute("data-short"), value.kind).toBe(false);
      cleanup();
      resetAgentsTab();
    }
  });

  it("HTML in what it was asked and what it gave back is text", async () => {
    const evil = "<img src=x onerror=alert(1)> hello";
    stubAgents({
      about: aboutFinished({
        asked: { first: evil, text: `${evil}\n\nmore`, cut: false, chars: 40, later: [], later_more: 0, after: [] },
        gave: { times: 1, worked_on: false, first: evil, text: evil, cut: false },
      }),
    });
    mount(rowOf(DONE));
    await part("gave");
    open("request");
    expect(screen.getByTestId("agent-glance").querySelector("img")).toBeNull();
    expect(text("agent-gave")).toContain("<img src=x");
    expect(text("agent-asked")).toContain("<img src=x");
  });
});

describe("an agent at work", () => {
  it.each([
    ["claude", rowOf(WORKS), "Searching fs_tail"],
    ["omp", { key: "k", run: undefined, agent: answer("omp").direct[0] }, "Running: git status"],
  ])("what it does now and what it said last, in the same places (%s)", async (harness, row, doing) => {
    stubAgents({ about: aboutAtWork() });
    mount(row, { harness });
    await part("now");
    expect([...screen.getByTestId("agent-glance").querySelectorAll("h4")].map((h) => h.textContent)).toEqual(["Asked", "Did", "Doing now"]);
    expect(text("agent-now-doing")).toBe(doing);
    expect(text("agent-now-said")).toBe("It said: The routes are in one file. Now the tests.");
    expect(screen.queryByTestId("agent-gave")).toBeNull();
    open("context");
    expect(text("agent-asked")).toContain("The project is a small web server.");
    expect(screen.getByTestId("agent-fold-later").textContent).toBe("2 later messages");
    open("later");
    expect(screen.getAllByTestId("agent-later").map((x) => x.textContent)).toEqual(["Look at the tests too.", "From Docs:The routes are listed in the docs as well."]);
  });

  it("without words yet the line for them is still there, so nothing moves when they come", async () => {
    const about = aboutAtWork();
    delete about.words;
    delete about.did;
    stubAgents({ about });
    mount(rowOf(WORKS));
    await part("now");
    expect(text("agent-now-said")).toBe("");
    expect(text("agent-did")).toContain("No steps yet.");
  });

  it("one that answered and is not called ended yet says both", async () => {
    stubAgents({ about: aboutAtWork({ gave: { times: 1, worked_on: false, first: "Found.", text: "Found.", cut: false } }) });
    mount(rowOf(WORKS, { pending: undefined }));
    await part("gave");
    expect(text("agent-now-doing")).toBe("It has answered.");
    expect(text("agent-gave")).toContain("Found.");
  });

  it("while its log is still being read the numbers say that they will grow", async () => {
    stubAgents({ about: { ...aboutAtWork({ partial: true }), asked: undefined } });
    mount(rowOf(WORKS));
    await part("did");
    expect(text("agent-asked")).toContain("Still being read.");
    expect(text("agent-did")).toContain("Still being read, the numbers will grow.");
  });
});

describe("an agent that failed", () => {
  it("says why at once, with the words of the log, above what it was asked", async () => {
    stubAgents({ about: aboutLimit() });
    mount(rowOf(LIMIT));
    await part("asked");
    expect(text("agent-trouble")).toBe("Stopped on a usage limitYou have hit your weekly limit.");
    expect(screen.getByTestId("agent-trouble").compareDocumentPosition(screen.getByTestId("agent-asked")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(text("agent-gave")).toContain("It stopped before it gave anything back.");
  });
  it("also when only the list knows it", async () => {
    stubAgents({ about: null });
    mount(rowOf(LIMIT, { why: "error", said: "The model did not answer." }));
    expect(text("agent-trouble")).toBe("Stopped on an errorThe model did not answer.");
  });
});

describe("what is not known has a sentence in its place", () => {
  it("no request, no steps, no result", async () => {
    stubAgents({ about: { ...aboutFinished(), asked: undefined, did: { steps: 0, groups: [] }, gave: undefined } });
    mount(rowOf(DONE));
    await part("gave");
    expect(text("agent-asked")).toContain("Its request was not found in the log.");
    expect(text("agent-did")).toContain("No steps.");
    expect(text("agent-gave")).toContain("It gave nothing back.");
  });

  it("a daemon without the route: how it stands, and where the rest is", async () => {
    stubAgents({ about: null });
    mount(rowOf(DONE));
    expect((await part("no-summary")).textContent).toBe("Its summary is not available. Open large shows all it said and did.");
    expect(text("agent-state")).toBe("Finished, took 3 min");
    expect(text("agent-quiet")).toContain("sonnet");
  });

  it("no log at all: nothing is asked for", async () => {
    const d = stubAgents({ about: aboutFinished() });
    mount(rowOf(DONE, { readable: false }));
    await act(async () => void (await new Promise((r) => setTimeout(r, 20))));
    expect(text("agent-glance")).toContain("Its log is not there.");
    expect(d.asked).toEqual([]);
  });

  it("while it loads the titles stand where they will stay", () => {
    stubAgents({ about: aboutFinished() });
    mount(rowOf(DONE));
    expect([...screen.getByTestId("agent-loading").querySelectorAll("h4")].map((h) => h.textContent)).toEqual(["Asked", "Did", "Gave back"]);
  });

  it("tried again, and started by another agent: the quiet line says it", async () => {
    stubAgents({ about: aboutFinished() });
    mount(rowOf(DONE, { tries: 2, earlier_ids: ["x"], parent: "p1" }));
    await part("gave");
    expect(text("agent-quiet")).toContain("started by the one called p1 \u00b7 second try");
    expect(text("agent-quiet")).toContain("This page tells the last try.");
  });
});

describe("what is asked for only when it is opened", () => {
  const cut = (): Wire => aboutFinished({ asked: { first: "Check the wire.", text: "Check the wire. And", cut: true, chars: 5000, later: [], later_more: 0, after: [] } });

  it("the whole of a request that was cut: once", async () => {
    const d = stubAgents({ about: cut(), request: askedWhole() });
    mount(rowOf(DONE));
    await part("asked");
    const reads = (): string[] => d.asked.filter((u) => u.includes("/asked"));
    expect(reads()).toEqual([]);
    open("request");
    await waitFor(() => expect(text("agent-asked")).toContain("to the last line."));
    open("request");
    open("request");
    expect(reads()).toEqual([`/api/terms/${TERM}/agents/a0000000000000007/asked?run=${RUN}`]);
  });

  it("the rest could not be read: the start stays, and it is said", async () => {
    stubAgents({ about: cut(), request: null });
    mount(rowOf(DONE));
    await part("asked");
    open("request");
    await waitFor(() => expect(text("agent-asked")).toContain("The rest of it could not be read."));
    expect(text("agent-asked")).toContain("Check the wire. And");
  });

  it("the steps of a kind, with their result; read again when there is news, and the rows stay meanwhile", async () => {
    let more = false;
    const d = stubAgents({
      about: aboutAtWork({ did: { steps: 2, groups: [{ kind: "check", count: 2, calls: 2, failed: 1 }] } }),
      steps: () => (more ? stepsOfChecks({ total: 3, more: 1 }) : stepsOfChecks()),
    });
    const { again } = mount(rowOf(WORKS));
    await part("did");
    expect(d.asked.some((u) => u.includes("/steps"))).toBe(false);
    open("check");
    const rows = await screen.findByTestId("agent-steps-check");
    expect(d.asked.filter((u) => u.includes("/steps"))).toEqual([`/api/terms/${TERM}/agents/a0000000000000009/steps?kind=check`]);
    const steps = within(rows).getAllByTestId("agent-step");
    expect(steps.map((x) => x.dataset.result)).toEqual(["failed", "ok"]);
    expect(steps[0].textContent).toContain("cargo test -p demo");
    expect(steps[0].textContent).toContain("failed: Exit code 101");
    more = true;
    d.about = aboutAtWork({ rev: "91-1-0", did: { steps: 3, groups: [{ kind: "check", count: 3, calls: 3, failed: 1 }] } });
    await again();
    expect(screen.getByTestId("agent-steps-check")).toBe(rows);
    await waitFor(() => expect(text("agent-did")).toContain("1 older step is not shown."));
    expect(within(rows).getAllByTestId("agent-step")[0]).toBe(steps[0]);
  });
});

describe("Copy and Quote", () => {
  const quote = vi.fn();
  let gone: () => void = () => undefined;
  const writeText = vi.fn(async (_text: string) => undefined);
  const setup = (): void => {
    quote.mockClear();
    writeText.mockClear();
    gone = tellQuotePlace(TERM, { field: () => ({ quote }), brackets: () => true });
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  };
  afterEach(() => gone());

  it("the result goes to the prompt as Markdown and to the clipboard, never as JSON", async () => {
    setup();
    stubAgents({ about: aboutFinished() });
    mount(rowOf(DONE));
    await part("gave");
    fireEvent.click(screen.getByTestId("agent-quote-result"));
    expect(quote.mock.calls[0][0]).toContain("> **Summary:** Two fields differ from the docs.");
    expect(quote.mock.calls[0][0]).toContain("> - rename the field");
    // What covers the terminal makes room.
    expect(onQuoted).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId("agent-copy-result"));
    await waitFor(() => expect(writeText).toHaveBeenCalledTimes(1));
    expect(writeText.mock.calls[0][0]).toMatch(/^\*\*Summary:\*\* Two fields/);
  });

  it("a cut request is read whole first; when that fails nothing is quoted", async () => {
    setup();
    const asked = { first: "Check the wire.", text: "Check the wire. And", cut: true, chars: 5000, later: [], later_more: 0, after: [] };
    const d = stubAgents({ about: aboutFinished({ asked }), request: null });
    mount(rowOf(DONE));
    await part("asked");
    fireEvent.click(screen.getByTestId("agent-quote-request"));
    await act(async () => void (await new Promise((r) => setTimeout(r, 30))));
    expect(quote).not.toHaveBeenCalled();
    cleanup();
    d.request = askedWhole();
    mount(rowOf(DONE));
    await part("asked");
    fireEvent.click(screen.getByTestId("agent-quote-request"));
    await waitFor(() => expect(quote).toHaveBeenCalledTimes(1));
    expect(quote.mock.calls[0][0]).toContain("to the last line.");
  });

  it("nothing given back: nothing to copy", async () => {
    stubAgents({ about: aboutLimit() });
    mount(rowOf(LIMIT));
    await part("gave");
    expect(screen.queryByTestId("agent-copy-result")).toBeNull();
    expect(screen.queryByTestId("agent-quote-result")).toBeNull();
  });
});

it("an answer that did not change draws nothing again", async () => {
  const d = stubAgents({ about: (url: string) => (url.includes("rev=") ? { schema: "kb-agent-about/1", available: true, as_of_unix: NOW + 3, rev: "71-48213-9120", unchanged: true, partial: false } : aboutFinished()) });
  const { again } = mount(rowOf(DONE));
  const gave = await part("gave");
  await again();
  expect(d.asked.at(-1)).toContain("rev=71-48213-9120");
  expect(screen.getByTestId("agent-gave")).toBe(gave);
  expect(text("agent-gave")).toContain("Two fields differ from the docs.");
});
