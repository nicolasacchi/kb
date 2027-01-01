// @vitest-environment jsdom
// RUNS - the Run of a daemon that runs commands itself: two presses, ticks, what is sent, the small
// terminal's place, the password field of the phone, going on after a failure, the result for the
// agent, and a block that finds its run again. The daemon is a fake; everything here is invented.

import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import type { MutableRefObject, ReactElement } from "react";
import type { TermRun } from "../../api/generated/TermRun";
import type { TermRunStart } from "../../api/generated/TermRunStart";
import { openRunsOf } from "./openRuns";
import { CONFIRM_DWELL_MS } from "./confirmGuard";
import { ConvPhoneContext } from "./ConvIcon";
import { __resetConvMarkdownCache, ConvMarkdown } from "./ConvMarkdown";
import { ConvRunContext } from "./ConvRun";
import { EMPTY_CTX } from "./convLinks";
import { __resetRunsStores, RUN_POLL_MS, useRunsHost } from "./runsStore";
import { tellQuotePlace } from "../quote/quotePlace";
import { ConvProvisionalContext } from "./tailContext";

const h = vi.hoisted(() => ({
  typed: [] as string[],
  quoted: [] as string[],
  online: true,
  props: [] as Array<{ typing: boolean; takes: boolean; alive: boolean }>,
}));
vi.mock("./RunScreen", () => ({
  default: (p: { handle: MutableRefObject<{ send(d: string): boolean } | null>; typing: boolean; takes: boolean; alive: boolean; run: string }) => {
    h.props.push({ typing: p.typing, takes: p.takes, alive: p.alive });
    p.handle.current = {
      send: (d) => {
        if (h.online) h.typed.push(d);
        return h.online;
      },
    };
    return <div data-testid="run-screen" data-run={p.run} />;
  },
}));
vi.mock("../useTerms", () => ({ useTerms: () => ({ terms: [{ id: "term1", cwd: "/work/shop" }], isLoading: false, isError: false }) }));
vi.mock("../quote/quote", () => ({
  quoteOnPrompt: (_t: string, _h: string, text: string) => {
    h.quoted.push(text);
    return true;
  },
}));
vi.mock("../termStyles", () => ({ terminalKind: () => "dark" }));

const TURN = "t-000000000001";
const FENCE = "```";
const fence = (lang: string, body: string): string => `Try this:\n\n${FENCE}${lang}\n${body}\n${FENCE}`;
const TWO = fence("sh", "npm run lint\nnpm run build");

/** The daemon. */
let runs: TermRun[];
let calls: Array<{ path: string; body: unknown }>;
let refuse: { on: string; status: number; type: string; detail: string } | null;
let found: string[];
let listed: number;
let output: string;

const mk = (start: TermRunStart, o: Partial<TermRun> = {}): TermRun => ({
  run: `r${calls.length}`, term: "term1", block: start.block, shell: start.shell, script: start.script, cwd: "/work/shop",
  steps: start.steps.map((text, i) => ({ text, state: i === 0 ? "running" : "waiting", code: null, signal: null, started_at: null, ended_at: null })),
  state: "running", go_on: null, password: false, still_running: false, started_at: calls.length, ended_at: null, ...o,
});
const change = (o: Partial<TermRun>, states?: Array<TermRun["steps"][number]["state"]>): void => {
  runs = runs.map((r, i) => (i === runs.length - 1 ? { ...r, ...o, steps: r.steps.map((s, k) => (states ? { ...s, state: states[k], code: states[k] === "failed" ? 2 : 0 } : s)) } : r));
};

function answer(path: string, body: unknown): unknown {
  if (path === "" && body === undefined) {
    listed += 1;
    return { runs, elsewhere: [] };
  }
  if (path === "") {
    const run = mk(body as TermRunStart);
    runs = [...runs, run];
    return run;
  }
  if (path === "/programs") return { found: (body as { names: string[] }).names.map((n) => found.includes(n)) };
  const [, id, op] = path.split("/");
  if (op === "go") change({ state: "running", go_on: null }, ["failed", "running"]);
  if (op === "stop") change({ state: "stopped" }, ["stopped", "waiting"]);
  if (op === "text") return { text: output, cut: false };
  if (op === "close") {
    runs = runs.filter((r) => r.run !== id);
    return { closed: true };
  }
  return runs.find((r) => r.run === id);
}

function View({ text, phone = false, provisional = null, harness = "claude" }: { text: string; phone?: boolean; provisional?: string | null; harness?: string }): ReactElement {
  const host = useRunsHost("term1", harness, true);
  return (
    <ConvRunContext.Provider value={{ state: "busy", run: async () => ({ ok: true }), runs: host }}>
      <ConvProvisionalContext.Provider value={provisional}>
        <ConvPhoneContext.Provider value={phone}>
          <ConvMarkdown text={text} ctx={EMPTY_CTX} hitKey={`${TURN}:0`} />
        </ConvPhoneContext.Provider>
      </ConvProvisionalContext.Provider>
    </ConvRunContext.Provider>
  );
}

const tid = (id: string): HTMLElement | null => document.querySelector(`[data-testid="${id}"]`);
const realTimeout = globalThis.setTimeout;
const settle = async (ms = 0): Promise<void> => {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
    // The lazy screen and the fake daemon answer on the real queue.
    await new Promise<void>((done) => realTimeout(done, 0));
  });
};
const press = async (id: string, detail = 1): Promise<void> => {
  fireEvent.click(tid(id)!, { detail });
  await settle();
};
const posts = (path: RegExp): unknown[] => calls.filter((c) => c.body !== undefined && path.test(c.path)).map((c) => c.body);
async function show(ui: ReactElement): Promise<ReturnType<typeof render>> {
  const r = render(ui);
  await settle();
  return r;
}
async function start(): Promise<void> {
  await press("run-run");
  await settle(CONFIRM_DWELL_MS);
  await press("run-now");
}

beforeAll(async () => {
  await import("./RunScreen");
});
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  __resetConvMarkdownCache();
  __resetRunsStores();
  runs = [];
  calls = [];
  refuse = null;
  found = [];
  listed = 0;
  output = "$ npm run lint\nok\n";
  h.typed = [];
  h.quoted = [];
  h.props = [];
  h.online = true;
  vi.stubGlobal("fetch", async (input: string, init?: { body?: string; headers?: Record<string, string> }) => {
    const path = input.split("/api/terms/term1/runs")[1];
    const body = init?.body === undefined ? undefined : (JSON.parse(init.body) as unknown);
    expect(init?.headers?.["X-Kb-Intent"]).toBe("terminal");
    calls.push({ path, body });
    if (refuse !== null && refuse.on === (body === undefined ? "read" : "write")) {
      return new Response(JSON.stringify({ type: refuse.type, detail: refuse.detail }), { status: refuse.status });
    }
    return new Response(JSON.stringify(answer(path, body)));
  });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("two presses", () => {
  it("there is one Run, whatever the agent does, and the first press only shows", async () => {
    await show(<View text={TWO} />);
    expect(tid("convmd-run")).toBeNull();
    await press("run-run");
    expect(posts(/^$/)).toEqual([]);
    expect([...tid("run-list")!.querySelectorAll("code")].map((c) => c.textContent)).toEqual(["npm run lint", "npm run build"]);
    expect(tid("run-sure")!.textContent).toContain("/work/shop");
    expect(tid("run-now")!.textContent).toBe("Run now (2 commands)");
    expect(document.activeElement).toBe(tid("run-now"));
  });

  it("the second has to be another gesture: not at once, not a double click, not a held key", async () => {
    await show(<View text={TWO} />);
    await press("run-run");
    await press("run-now");
    await settle(CONFIRM_DWELL_MS);
    await press("run-now", 2);
    fireEvent.keyDown(tid("run-now")!, { key: "Enter", repeat: true });
    await press("run-now", 0);
    expect(posts(/^$/)).toEqual([]);
    fireEvent.keyUp(tid("run-now")!, { key: "Enter" });
    await press("run-now", 0);
    expect(posts(/^$/)).toHaveLength(1);
  });

  it("what is sent is what was shown, without the command that lost its tick", async () => {
    await show(<View text={TWO} />);
    await press("run-run");
    fireEvent.click(tid("run-list")!.querySelectorAll("input")[0]);
    expect(tid("run-now")!.textContent).toBe("Run now (1 command)");
    await settle(CONFIRM_DWELL_MS);
    await press("run-now");
    expect(posts(/^$/)).toEqual([expect.objectContaining({ shell: "sh", script: false, steps: ["npm run build"], look: "dark" })]);
  });

  it("a script is one step as it stands", async () => {
    const code = "for f in a b; do\n  echo $f   # $ x\ndone";
    await show(<View text={fence("bash", code)} />);
    await start();
    expect(posts(/^$/)).toEqual([expect.objectContaining({ shell: "bash", script: true, steps: [code] })]);
  });

  it("without a tick nothing runs; Escape and Cancel take it back", async () => {
    await show(<View text={TWO} />);
    await press("run-run");
    for (const box of tid("run-list")!.querySelectorAll("input")) fireEvent.click(box);
    await settle(CONFIRM_DWELL_MS);
    expect(tid("run-now")!.getAttribute("aria-disabled")).toBe("true");
    await press("run-now");
    expect(posts(/^$/)).toEqual([]);
    fireEvent.keyDown(tid("run-now")!, { key: "Escape" });
    await settle();
    expect(tid("run-sure")).toBeNull();
    expect(document.activeElement).toBe(tid("run-run"));
  });

  it("a refusal is said where it happened, with the number the person sees", async () => {
    await show(<View text={TWO} />);
    await press("run-run");
    fireEvent.click(tid("run-list")!.querySelectorAll("input")[0]);
    await settle(CONFIRM_DWELL_MS);
    refuse = { on: "write", status: 409, type: "urn:kb:errors:terminal-run-syntax", detail: "Command 1 is not complete or has a mistake in it. Nothing was started." };
    await press("run-now");
    expect(tid("run-error")!.textContent).toBe("Command 2 is not complete or has a mistake in it. Nothing was started.");
    expect(tid("run-sure")).not.toBeNull();
  });
});

describe("where it is offered", () => {
  it("not in the turn that is still being written", async () => {
    await show(<View text={TWO} provisional={TURN} />);
    expect(tid("run-run")).toBeNull();
    expect(calls).toEqual([]);
  });

  it("a block without a language has a quieter button when its words are programs of that machine", async () => {
    found = ["npm"];
    await show(<View text={fence("", "cd web\nnpm test")} />);
    await settle();
    expect(tid("run-run")!.hasAttribute("data-quiet")).toBe(true);
    expect(posts(/^\/programs$/)).toEqual([{ names: ["npm"] }]);
  });

  it("a value alone in a plain block is not sent anywhere", async () => {
    await show(<View text={`${fence("", `ghp_${"a1B2".repeat(9)}`)}\n\n${fence("", "hunter2-Prod@2026 now")}`} />);
    await settle();
    expect(posts(/programs/)).toEqual([]);
    expect(tid("run-run")).toBeNull();
  });

  it("and none when they are not", async () => {
    await show(<View text={fence("", "Name Size\nshop 3")} />);
    await settle();
    expect(tid("run-run")).toBeNull();
    expect(document.querySelector("pre")!.textContent!.trimEnd()).toBe("Name Size\nshop 3");
  });

  it("a hidden character: its code, no Run and no Copy", async () => {
    await show(<View text={fence("sh", "rm -r ./a\u200b-old")} />);
    expect(tid("run-code")!.textContent).toBe("U+200B");
    expect(tid("run-refused")).not.toBeNull();
    expect(tid("run-run")).toBeNull();
    expect(tid("convmd-copy")).toBeNull();
  });

  it("a machine with an old kb-term says its one line in the place of the button", async () => {
    refuse = { on: "read", status: 409, type: "urn:kb:errors:terminal-runner-too-old", detail: "kb-term on this machine needs an update to run commands here." };
    await show(<View text={TWO} />);
    expect(tid("run-too-old")!.textContent).toBe("kb-term on this machine needs an update to run commands here.");
    expect(tid("run-run")).toBeNull();
  });

  it("a daemon that turned it off offers nothing", async () => {
    refuse = { on: "read", status: 404, type: "urn:kb:errors:terminal-exec-disabled", detail: "off" };
    await show(<View text={TWO} />);
    expect(tid("run-run")).toBeNull();
  });
});

describe("while it runs", () => {
  it("is asked for once a second, until it is over", async () => {
    await show(<View text={TWO} />);
    await start();
    expect(tid("run-status")!.textContent).toBe("Running");
    expect(tid("run-screen")).not.toBeNull();
    const before = listed;
    await settle(RUN_POLL_MS);
    expect(listed).toBe(before + 1);
    change({ state: "done" }, ["done", "done"]);
    await settle(RUN_POLL_MS);
    expect(tid("run-status")!.textContent).toBe("Done");
    const over = listed;
    await settle(RUN_POLL_MS * 5);
    expect(listed).toBe(over);
  });

  it("Stop stops", async () => {
    await show(<View text={TWO} />);
    await start();
    await press("run-stop");
    expect(posts(/\/stop$/)).toHaveLength(1);
    expect(tid("run-status")!.textContent).toBe("Stopped");
    expect(tid("run-again")!.textContent).toBe("Start again");
  });

  it("the phone has a field: for an answer always, for a password one that hides it; it goes to the program only", async () => {
    await show(<View text={TWO} phone />);
    await start();
    const input = (): HTMLInputElement => tid("run-type")!.querySelector("input")!;
    expect(input().type).toBe("text");
    change({ password: true });
    await settle(RUN_POLL_MS);
    expect(tid("run-status")!.textContent).toBe("Waiting for your password");
    expect(input().type).toBe("password");
    const sent = calls.length;
    fireEvent.change(input(), { target: { value: "open-sesame" } });
    h.online = false;
    fireEvent.submit(tid("run-type")!);
    expect(input().value).toBe("open-sesame");
    h.online = true;
    fireEvent.submit(tid("run-type")!);
    expect(h.typed).toEqual(["open-sesame\r"]);
    expect(input().value).toBe("");
    expect(calls.slice(sent)).toEqual([]);
  });

  it("the computer types in the terminal: it takes the keyboard for a password", async () => {
    await show(<View text={TWO} />);
    await start();
    expect(tid("run-type")).toBeNull();
    change({ password: true });
    await settle(RUN_POLL_MS);
    expect(h.props.at(-1)).toMatchObject({ typing: true, takes: true });
  });
});

describe("after it", () => {
  async function failed(): Promise<void> {
    await show(<View text={fence("sh", "a\nb\nc")} />);
    await start();
    change({ state: "failed", go_on: 2 }, ["done", "failed", "waiting"]);
    await settle(RUN_POLL_MS);
  }

  it("going on shows what is left and needs the second press", async () => {
    await failed();
    expect(tid("run-again")!.textContent).toBe("Go on from command 2");
    await press("run-again");
    expect(posts(/\/go$/)).toEqual([]);
    await settle(CONFIRM_DWELL_MS);
    await press("run-now");
    expect(posts(/\/go$/)).toEqual([{ from: 2, steps: ["b", "c"] }]);
  });

  it("the command that failed can be left out", async () => {
    await failed();
    await press("run-pass");
    await settle(CONFIRM_DWELL_MS);
    await press("run-now");
    expect(posts(/\/go$/)).toEqual([{ from: 3, steps: ["c"] }]);
  });

  it("with its shell gone only Start again is left", async () => {
    await failed();
    change({ go_on: null });
    fireEvent(document, new Event("visibilitychange"));
    await settle();
    expect(tid("run-again")!.textContent).toBe("Start again");
    expect(tid("run-pass")).toBeNull();
  });

  it("the result goes into the message, and only there", async () => {
    await show(<View text={TWO} />);
    await start();
    change({ state: "done" }, ["done", "done"]);
    await settle(RUN_POLL_MS);
    await press("run-give");
    expect(h.quoted).toEqual(["I ran these commands. Done.\n$ npm run lint\nok"]);
    expect(tid("run-hint")!.textContent).toContain("It stays written in the conversation.");
    expect(tid("run-give")).toBeNull();
  });

  it("omp gets the same 200 lines on its prompt; its message field takes one paste", async () => {
    output = Array.from({ length: 150 }, (_, i) => `line ${i}`).join("\n");
    await show(<View text={TWO} harness="omp" />);
    await start();
    change({ state: "done" }, ["done", "done"]);
    await settle(RUN_POLL_MS);
    await press("run-give");
    expect(h.quoted.at(-1)).toBe(`I ran these commands. Done.\n${output}`);
    cleanup();
    const leave = tellQuotePlace("term1", { field: () => ({ quote: () => undefined }) });
    await show(<View text={TWO} harness="omp" />);
    await press("run-give");
    leave();
    expect(h.quoted).toHaveLength(2);
    expect(h.quoted[1].split("\n")).toHaveLength(87);
    expect(h.quoted[1]).toContain("This is the end of the output:");
  });

  it("a block finds its run again on a new page, and Close gives the block back", async () => {
    const first = await show(<View text={TWO} />);
    await start();
    change({ state: "done" }, ["done", "done"]);
    first.unmount();
    __resetRunsStores();
    await show(<View text={TWO} />);
    expect(tid("run-status")!.textContent).toBe("Done");
    expect(openRunsOf("term1")).toBe(1);
    await press("run-close");
    expect(tid("run-run")).not.toBeNull();
    expect(document.querySelector("pre")!.textContent!.trimEnd()).toBe("npm run lint\nnpm run build");
    expect(openRunsOf("term1")).toBe(0);
  });
});
