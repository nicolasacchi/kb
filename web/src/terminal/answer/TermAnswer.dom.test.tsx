// @vitest-environment jsdom
//
// Answer from the list, through the real panel, key map, client and screen store: only fetch is faked.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { DispatchAct } from "../../api/dispatch";
import { queryClient } from "../../api/queryClient";
import type { BlockedRequest } from "../../api/generated/BlockedRequest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { LIVE_SESSIONS_KEY } from "../../hooks/useLiveSessions";
import { __resetAnswered } from "../../lib/answeredHere";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { joinHub, type HubRow, type WholeTermRow } from "../hub/termHub";
import {
  JUST_TYPED_TYPE,
  PROMPT_ABRIDGED_TYPE,
  PROMPT_ANSWERED_TYPE,
  PROMPT_CHANGED_TYPE,
  SCREEN_UNREAD_TYPE,
} from "../phone/driveApi";
import { OMP_QUESTION_HOW } from "../phone/choiceKeys";
import { SETTLE_MS } from "../pressGuards";
import { TermAnswer, type TermAnswerProps } from "./TermAnswer";
import {
  ABRIDGED_COPY,
  ANSWERED_COPY,
  ANSWER_FREE_MS,
  ANSWER_LATE_MS,
  CUT_COPY,
  JUST_TYPED_COPY,
  LATE_COPY,
  SCREEN_AGAIN_MS,
  SCREEN_EVERY_MS,
  SENT_COPY,
  STALE_PROMPT_COPY,
  UNREAD_COPY,
  UNSEEN_COPY,
} from "./useAnswer";

const said = vi.hoisted(() => ({ err: vi.fn(), info: vi.fn() }));
vi.mock("../../lib/toast", () => ({ toast: { err: said.err, ok: vi.fn(), info: said.info } }));

const REQUEST = { kind: "permission", tool: "Bash", summary: "cargo test" } as const;
/** The daemon's read of a screen with that prompt on it; its token stands for the lines. */
const asks = (...lines: string[]): Answer => ({
  status: 200,
  body: { text: `done\n${lines.join("\n")}\n`, truncated: false, prompt: { lines, token: `token of ${lines.join("/")}` } },
});
const tokenOf = (a: Answer): string => (a.body as { prompt: { token: string } }).prompt.token;
/** One without: the approved tool runs, say. */
const RUNS: Answer = { status: 200, body: { text: "Running\n", truncated: false, prompt: null } };
/** What the card says of `REQUEST`; the rows here name no folder. */
const SAYS = "Claude wants to run a command.";
const YES_NO = asks(" Do you want to proceed?", " \u276f 1. Yes", "   2. No");
const NEXT = asks(" Remove it?", " \u276f 1. Yes", "   2. No");

const CHOICE = { kind: "question", question: "Which?", options: ["Alpha", "Beta"] } satisfies BlockedRequest;
/** The screen of that choice with one option marked. */
const marks = (label: string): Answer => asks(...CHOICE.options.map((o) => `${o === label ? " \u276f" : "  "} ${o}`));

interface Sent {
  url: string;
  body: unknown;
}
interface Answer {
  status: number;
  body: unknown;
}
const wire = {
  sent: [] as Sent[],
  reads: [] as string[],
  /** The answer to the next keys request; empty: 200. A promise holds the request open. */
  keys: [] as Array<Answer | Promise<Answer>>,
  screen: YES_NO,
  /** Set: the next read of the screen is answered with this, whenever that is. */
  slow: null as Promise<Answer> | null,
  /** Null: dispatch is off. */
  acts: null as Array<Partial<DispatchAct>> | null,
  dispatchHeld: null as Promise<void> | null,
};

const reply = ({ status, body }: Answer): Response =>
  ({ ok: status < 400, status, statusText: "", json: async () => body }) as unknown as Response;

let client: QueryClient;

beforeEach(() => {
  vi.useFakeTimers();
  Object.assign(wire, {
    sent: [],
    reads: [],
    keys: [],
    screen: YES_NO,
    slow: null,
    acts: null,
    dispatchHeld: null,
  });
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  said.err.mockReset();
  said.info.mockReset();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string, init?: RequestInit) => {
      if (input.endsWith("/perm-decision")) {
        wire.sent.push({ url: input, body: JSON.parse(String(init?.body)) });
        return reply((await wire.keys.shift()) ?? { status: 200, body: { ids: ["d-9"] } });
      }
      if (input.startsWith("/api/dispatch")) {
        if (wire.dispatchHeld !== null) await wire.dispatchHeld;
        return wire.acts === null ? reply({ status: 404, body: null }) : reply({ status: 200, body: { items: wire.acts, next_cursor: null } });
      }
      if (input.endsWith("/read")) {
        wire.reads.push(input);
        const { slow } = wire;
        wire.slow = null;
        return reply(slow === null ? wire.screen : await slow);
      }
      if (input.endsWith("/keys")) {
        wire.sent.push({ url: input, body: JSON.parse(String(init?.body)) });
        return reply((await wire.keys.shift()) ?? { status: 200, body: {} });
      }
      throw new Error(`unexpected request: ${input}`);
    }),
  );
});
afterEach(() => {
  cleanup();
  client.clear();
  __resetAnswered();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

/** Let what is due happen, `ms` from now. */
async function pass(ms = 20): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

function rowOf(live: Partial<LiveStatusRow> = {}, term: Partial<WholeTermRow> = {}): HubRow {
  return joinHub(
    [mkTerm("a", term)],
    [mkLive("s-a", { term: "a", blocked: true, blocked_since_unix: 100, request: { ...REQUEST }, ...live })],
    { labels: { a: "Build" }, pins: new Set() },
  )[0];
}

const tree = (row: HubRow, props: Partial<TermAnswerProps> = {}) => (
  <QueryClientProvider client={client}>
    <ul>
      <li>
        <a href="/terminals/a" data-term="a">
          open
        </a>
        <TermAnswer row={row} place="row" {...props} />
      </li>
    </ul>
  </QueryClientProvider>
);

async function show(row: HubRow, props: Partial<TermAnswerProps> = {}) {
  const view = render(tree(row, props));
  // Whether Dispatch holds it, then the screen; then the answers have stood still for a while.
  await pass();
  await pass();
  await pass(SETTLE_MS);
  return { change: (next: HubRow) => view.rerender(tree(next, props)) };
}

const panel = (): HTMLElement | null => screen.queryByTestId("term-answer");
const key = (id: string): HTMLElement => screen.getByTestId(`answer-${id}`);
const note = (): string => screen.getByTestId("answer-note").textContent ?? "";
const off = (id: string): boolean => key(id).getAttribute("aria-disabled") === "true";
async function press(id: string): Promise<void> {
  fireEvent.click(key(id));
  // The keys, then what follows them.
  await pass();
  await pass();
}

describe("what is asked", () => {
  it("says it in words and shows the prompt on the screen, with Allow once and Deny in front", async () => {
    await show(rowOf());
    expect(screen.getByTestId("answer-question").textContent).toBe(SAYS);
    // The prompt alone, not what stands above it.
    expect(screen.getByTestId("answer-screen").textContent).toBe(" Do you want to proceed?\n \u276f 1. Yes\n   2. No");
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual(["Allow once", "Deny"]);
    expect([key("1").textContent, key("Esc").textContent]).toEqual(["Allow once", "Deny"]);
    // "2. No" is Deny by another key, and y and n name no option of the prompt.
    for (const id of ["2", "3", "y", "n", "more", "Enter", "Up", "Down"]) expect(screen.queryByTestId(`answer-${id}`), id).toBeNull();
    expect(wire.sent).toEqual([]);
  });

  it("an answer that allows more than this one call comes after them, in the program's own words", async () => {
    wire.screen = asks(" Go?", " \u276f 1. Yes", "   2. Yes, and don't ask again for: cargo", "   3. No");
    await show(rowOf());
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual(["Allow once", "Deny", "Yes, and don't ask again for: cargo"]);
    await press("2");
    expect(wire.sent.map((s) => (s.body as { keys: string[] }).keys)).toEqual([["2"]]);
  });

  it("a command that is hard to undo is marked, also in a part that only the screen has", async () => {
    wire.screen = asks(" Bash command", "   cargo test && rm -rf build", " Go?", " \u276f 1. Yes", "   2. No");
    await show(rowOf());
    expect(screen.getAllByTestId("perm-act").map((e) => e.dataset.act)).toEqual(["delete"]);
  });

  it("the digits from 5 on are behind a button, as far as there are options", async () => {
    wire.screen = asks(" Which?", ...Array.from({ length: 6 }, (_, i) => `${i === 0 ? " \u276f" : "  "} ${i + 1}. Option`));
    await show(rowOf({ request: { kind: "question", question: "Which?" } }));
    expect(screen.queryByTestId("answer-5")).toBeNull();
    fireEvent.click(key("more"));
    expect(key("6")).toBeTruthy();
    expect(screen.queryByTestId("answer-7")).toBeNull();
  });

  it("the group and every key are named with the terminal, also Allow once and Deny", async () => {
    await show(rowOf());
    const group = screen.getByRole("group", { name: "Answer Build" });
    // What was reported, then what the screen shows.
    const described = (group.getAttribute("aria-describedby") ?? "").split(" ").map((id) => document.getElementById(id)?.textContent);
    expect(described).toEqual([SAYS, screen.getByTestId("answer-screen").textContent]);
    expect(screen.getByRole("button", { name: "Allow once, Build" })).toBe(key("1"));
    expect(screen.getByRole("button", { name: "Deny, Build" })).toBe(key("Esc"));
    for (const b of screen.getAllByRole("button")) expect(b.getAttribute("aria-label")).toMatch(/, Build$/);
  });

  it("another prompt on the screen is read out; the first one, the end of a screen and the reading are not", async () => {
    const { change } = await show(rowOf());
    const region = screen.getByTestId("answer-screen");
    expect(region.getAttribute("aria-live")).toBe("polite");
    wire.screen = NEXT;
    change(rowOf({ blocked_since_unix: 101 }));
    expect(panel()?.textContent).toContain("Reading the screen\u2026");
    for (const status of screen.getAllByRole("status")) expect(status.textContent).not.toContain("Reading");
    await pass();
    expect(screen.getByTestId("answer-screen")).toBe(region);
    expect(region.textContent).toContain("Remove it?");
    wire.screen = RUNS;
    change(rowOf({ blocked_since_unix: 102 }));
    await pass();
    // What was reported, and beside it what the terminal shows instead.
    expect(region.textContent).toBe("cargo test");
    expect(region.getAttribute("aria-live")).toBe("off");
    expect(screen.getByTestId("answer-tail").textContent).toBe("Running");
  });

  it("a prompt that is not whole has no key, and it says why", async () => {
    wire.screen = { status: 200, body: { text: " make install\n \u276f 1. Yes\n", truncated: false, prompt: null, prompt_cut: true } };
    await show(rowOf());
    expect(screen.queryAllByRole("button")).toEqual([key("look")]);
    expect(note()).toBe(CUT_COPY);
  });

  it.each([
    ["claude", "Esc"],
    ["omp", "deny"],
  ])("%s: a command of which only a part is shown can be refused here, not approved", async (harness, id) => {
    const part = asks(" python3 - <<'PY' \u2026", " \u276f 1. Yes", "   2. No");
    Object.assign((part.body as { prompt: object }).prompt, { abridged: true });
    wire.screen = part;
    await show(rowOf({}, { harness }));
    expect(screen.getAllByRole("button")).toEqual([key(id), key("look")]);
    expect(note()).toBe(ABRIDGED_COPY);
    await press(id);
    expect(wire.sent).toEqual([{ url: "/api/terms/a/keys", body: { keys: ["Esc"], prompt: tokenOf(part) } }]);
  });

  it("a harness whose prompts were never observed: the options as text and where to answer, no key", async () => {
    await show(rowOf({ request: { kind: "question", question: "Which?", options: ["Alpha", "Beta"] } }, { harness: "codex" }));
    expect(screen.queryAllByRole("button")).toEqual([]);
    expect(screen.getAllByRole("listitem").map((l) => l.textContent)).toEqual(expect.arrayContaining(["Alpha", "Beta"]));
    expect(note()).toBe("Answer this in the terminal");
    expect(wire.reads).toEqual([]);
  });

  it("a row that asks nothing has no answers and makes no request", async () => {
    await show(rowOf({ blocked: false }));
    expect(panel()).toBeNull();
    expect(fetch).not.toHaveBeenCalled();
  });
});

describe("never blind", () => {
  it("the keys wait for the screen, which is read twice and then every two seconds", async () => {
    let open = (_a: Answer): void => undefined;
    wire.slow = new Promise<Answer>((done) => (open = done));
    await show(rowOf());
    expect(off("1")).toBe(true);
    await press("1");
    expect(wire.sent).toEqual([]);
    open(YES_NO);
    await pass();
    expect(off("1")).toBe(false);
    await pass(SCREEN_AGAIN_MS);
    expect(wire.reads).toEqual(["/api/terms/a/read", "/api/terms/a/read"]);
    await pass(SCREEN_EVERY_MS * 3 + 20);
    expect(wire.reads).toHaveLength(5);
  });

  it("a page nobody sees reads no screen; one that is back reads at once", async () => {
    const hidden = (v: boolean): void => {
      Object.defineProperty(document, "hidden", { configurable: true, get: () => v });
      document.dispatchEvent(new Event("visibilitychange"));
    };
    try {
      await show(rowOf());
      await pass(SCREEN_AGAIN_MS);
      hidden(true);
      await pass(60_000);
      expect(wire.reads).toHaveLength(2);
      hidden(false);
      await pass();
      expect(wire.reads).toHaveLength(3);
    } finally {
      Reflect.deleteProperty(document, "hidden");
    }
  });

  it("no answer panel, no reads", async () => {
    const { change } = await show(rowOf());
    change(rowOf({ blocked: false }));
    const before = wire.reads.length;
    await pass(60_000);
    expect(wire.reads).toHaveLength(before);
  });

  it("one read that failed takes nothing away; two say that the screen cannot be read", async () => {
    await show(rowOf());
    await pass(SCREEN_AGAIN_MS);
    wire.screen = { status: 503, body: { title: "Service Unavailable" } };
    await pass(SCREEN_EVERY_MS);
    expect(off("1")).toBe(false);
    await pass(SCREEN_EVERY_MS);
    expect(note()).toBe(UNREAD_COPY);
    wire.screen = YES_NO;
    await pass(SCREEN_EVERY_MS);
    expect(off("1")).toBe(false);
  });

  it("answered elsewhere: the prompt is gone within two seconds, and the rows are read again", async () => {
    await show(rowOf());
    await pass(SCREEN_AGAIN_MS);
    const again = vi.spyOn(client, "invalidateQueries");
    wire.screen = RUNS;
    await pass(SCREEN_EVERY_MS);
    expect(screen.queryByTestId("answer-keys")).toBeNull();
    expect(note()).toBe(UNSEEN_COPY);
    expect(again).toHaveBeenCalledWith({ queryKey: LIVE_SESSIONS_KEY });
  });

  it("a question that kb cannot confirm says so", async () => {
    await show(rowOf({ asks_unsure: true } as Partial<LiveStatusRow>));
    expect(screen.getByTestId("answer-question").textContent).toBe(SAYS);
    expect(panel()?.textContent).toContain("May still be waiting for you.");
  });

  it("a read begun for the question before is not taken for this one's", async () => {
    let open = (_a: Answer): void => undefined;
    wire.slow = new Promise<Answer>((done) => (open = done));
    const { change } = await show(rowOf());
    wire.screen = NEXT;
    change(rowOf({ blocked_since_unix: 101 }));
    await pass();
    open(YES_NO);
    await pass(SETTLE_MS);
    await press("1");
    expect(wire.sent.map((s) => (s.body as { prompt: string }).prompt)).toEqual([tokenOf(NEXT)]);
  });

  it("a screen that cannot be read, or shows no prompt, leaves no key, only the way to the terminal", async () => {
    wire.screen = { status: 503, body: { title: "Service Unavailable" } };
    await show(rowOf());
    expect(screen.queryAllByRole("button")).toEqual([]);
    expect(note()).toBe(UNREAD_COPY);
    cleanup();
    wire.screen = RUNS;
    await show(rowOf());
    expect(screen.queryAllByRole("button")).toEqual([key("look")]);
    expect(note()).toBe(UNSEEN_COPY);
    expect(screen.getByTestId("answer-tail").textContent).toBe("Running");
  });
});

describe("Look again", () => {
  it.each([
    ["claude", "1"],
    ["omp", "Enter"],
  ])("%s: a command that was opened in the terminal is read at once when asked for, and by itself soon after; nothing is typed", async (harness, id) => {
    const whole = asks(" python3 - <<'PY'", " print(1)", " \u276f 1. Yes", "   2. No");
    const part = asks(" python3 - <<'PY' \u2026", " \u276f 1. Yes", "   2. No");
    Object.assign((part.body as { prompt: object }).prompt, { abridged: true });
    wire.screen = part;
    await show(rowOf({}, { harness }));
    await pass(SCREEN_AGAIN_MS);
    expect(note()).toBe(ABRIDGED_COPY);
    wire.screen = whole;
    const before = wire.reads.length;
    act(() => key("look").focus());
    await press("look");
    expect(wire.reads.length).toBe(before + 1);
    expect(wire.sent).toEqual([]);
    expect(note()).toBe("");
    expect(screen.queryByTestId("answer-look")).toBeNull();
    // The button took the keyboard with it.
    expect(document.activeElement).toBe(screen.getByRole("link", { name: "open" }));
    await pass(SETTLE_MS);
    await press(id);
    expect(wire.sent.map((s) => (s.body as { prompt: string }).prompt)).toEqual([tokenOf(whole)]);
  });

  it("nobody has to ask: the next look finds the whole command", async () => {
    const part = asks(" python3 - \u2026", " \u276f 1. Yes", "   2. No");
    Object.assign((part.body as { prompt: object }).prompt, { abridged: true });
    wire.screen = part;
    await show(rowOf());
    await pass(SCREEN_AGAIN_MS);
    expect(note()).toBe(ABRIDGED_COPY);
    wire.screen = asks(" python3 -", " print(1)", " \u276f 1. Yes", "   2. No");
    await pass(SCREEN_EVERY_MS);
    expect(note()).toBe("");
    expect(off("1")).toBe(false);
  });

  it("is there for a question that was not seen, and not while an answer is on its way", async () => {
    wire.screen = RUNS;
    await show(rowOf());
    wire.screen = YES_NO;
    await press("look");
    expect(off("1")).toBe(false);
    await pass(SETTLE_MS);
    wire.screen = RUNS;
    await press("1");
    expect(note()).toBe(SENT_COPY);
    expect(screen.queryByTestId("answer-look")).toBeNull();
  });
});

describe("an answer", () => {
  it.each([
    ["claude", "1", ["1"]],
    ["claude", "Esc", ["Esc"]],
    ["omp", "deny", ["Esc"]],
  ])("%s, %s: the choice bar's keys, to its own terminal, with the token of the prompt on show", async (harness, id, keys) => {
    await show(rowOf({}, { harness }));
    await press(id);
    expect(wire.sent).toEqual([{ url: "/api/terms/a/keys", body: { keys, prompt: tokenOf(YES_NO) } }]);
  });

  it("goes once: two presses in a row, and any press while that prompt is on the screen, send nothing more", async () => {
    let done = (_a: Answer): void => undefined;
    wire.keys.push(new Promise<Answer>((resolve) => (done = resolve)));
    await show(rowOf());
    fireEvent.click(key("1"));
    fireEvent.click(key("1"));
    fireEvent.click(key("Esc"));
    await pass();
    expect(wire.sent).toHaveLength(1);
    expect(note()).toBe("Sending\u2026");
    done({ status: 200, body: {} });
    await pass();
    expect(note()).toBe(SENT_COPY);
    await pass(SETTLE_MS);
    await press("1");
    // The prompt has left the screen, and the session still says that it asks.
    wire.screen = RUNS;
    await pass(SCREEN_AGAIN_MS);
    expect(note()).toBe(SENT_COPY);
    await press("1");
    expect(wire.sent).toHaveLength(1);
  });

  it("the next question of the same prompt takes its own answer", async () => {
    await show(rowOf());
    wire.screen = NEXT;
    await press("1");
    expect(note()).toBe("");
    await pass(SETTLE_MS);
    await press("Esc");
    expect(wire.sent.map((s) => (s.body as { prompt: string }).prompt)).toEqual([tokenOf(YES_NO), tokenOf(NEXT)]);
  });

  it("a form with several questions is answered to its end: each step shows its own marked row at once", async () => {
    const steps = [
      asks(" Ask \u00b7 0 of 2 answered", " Which?", " \u276f \u25cb Alpha", "   \u25cb Beta", " \u25cb Which size?", "    Small   Large", "   Submit"),
      asks(" Ask \u00b7 1 of 2 answered", " \u2713 Which?", "    \u2713 Alpha   Beta", " Which size?", " \u276f \u25cb Small", "   \u25cb Large", "   Submit"),
      asks(" Ask \u00b7 2 of 2 answered", " \u2713 Which?", "    \u2713 Alpha   Beta", " \u2713 Which size?", "    \u2713 Small   Large", " \u276f Submit"),
    ];
    wire.screen = steps[0];
    await show(rowOf({ request: { ...CHOICE } }, { harness: "omp" }));
    expect(screen.getByTestId("answer-options").textContent).toBe("AlphaBeta");
    expect(screen.getByTestId("answer-how").textContent).toBe(OMP_QUESTION_HOW);
    const labels: Array<string | null> = [];
    for (const next of [steps[1], steps[2], RUNS]) {
      labels.push(key("Enter").textContent);
      wire.screen = next;
      await press("Enter");
      await pass(SETTLE_MS);
      // The options that were reported are those of the first question.
      if (next !== RUNS) expect(screen.queryByTestId("answer-options")).toBeNull();
    }
    expect(labels).toEqual(["\u25cb Alpha", "\u25cb Small", "Submit"]);
    expect(wire.sent.map((s) => s.body)).toEqual(steps.map((s) => ({ keys: ["Enter"], prompt: tokenOf(s) })));
    expect(note()).toBe(SENT_COPY);
  });

  it("the second report of an answered question brings no key back", async () => {
    const { change } = await show(rowOf());
    wire.screen = RUNS;
    await press("1");
    change(rowOf({ blocked_since_unix: 103 }));
    await pass(SETTLE_MS);
    expect(screen.queryByTestId("answer-keys")).toBeNull();
    expect(wire.sent).toHaveLength(1);
  });

  it("that nothing was heard of says so after a while, and stays off", async () => {
    await show(rowOf());
    await press("1");
    await pass(ANSWER_LATE_MS);
    expect(note()).toBe(LATE_COPY);
    expect(off("1")).toBe(true);
  });

  it("a prompt that did not take its key is still there later, and can be answered again", async () => {
    await show(rowOf());
    await press("1");
    await pass(ANSWER_FREE_MS);
    await pass(SETTLE_MS);
    expect(note()).toBe("");
    expect(off("1")).toBe(false);
    await press("Esc");
    expect(wire.sent.map((s) => (s.body as { keys: string[] }).keys)).toEqual([["1"], ["Esc"]]);
  });

  it("one that has left the screen stays answered, however long the agent says nothing", async () => {
    await show(rowOf());
    wire.screen = RUNS;
    await press("1");
    await pass(ANSWER_FREE_MS + SETTLE_MS);
    expect(note()).toBe(LATE_COPY);
    expect(off("1")).toBe(true);
  });

  it("Enter carries the marked option; Up and Down move it, without a token, and the screen is read again", async () => {
    wire.screen = marks("Alpha");
    await show(rowOf({ request: { ...CHOICE } }, { harness: "omp" }));
    expect(screen.getByRole("button", { name: "Alpha, Build" })).toBe(key("Enter"));
    wire.screen = marks("Beta");
    await press("Down");
    expect(screen.getByTestId("answer-screen").textContent).toBe("   Alpha\n \u276f Beta");
    expect(key("Enter").textContent).toBe("Beta");
    await pass(SETTLE_MS);
    await press("Enter");
    expect(wire.sent.map((s) => s.body)).toEqual([{ keys: ["Down"] }, { keys: ["Enter"], prompt: tokenOf(marks("Beta")) }]);
  });
});

describe("the page's rows after an answer", () => {
  const cached = (): boolean | undefined => client.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)?.[0].blocked;
  const showCached = async (live: Partial<LiveStatusRow> = {}, harness = "claude"): Promise<void> => {
    const row = rowOf(live, { harness });
    client.setQueryData(LIVE_SESSIONS_KEY, [row.live]);
    await show(row);
  };

  it("a permission is off them with the key", async () => {
    await showCached();
    expect(cached()).toBe(true);
    await press("1");
    expect(cached()).toBe(false);
  });

  it("not when only the selection moved, nor when the key was refused", async () => {
    wire.screen = marks("Alpha");
    await showCached({ request: { ...CHOICE } }, "omp");
    await press("Down");
    expect(cached()).toBe(true);
    cleanup();
    wire.screen = YES_NO;
    await showCached();
    wire.keys.push({ status: 409, body: { type: PROMPT_CHANGED_TYPE, detail: "refused" } });
    await press("1");
    expect(cached()).toBe(true);
  });

  it("a question stays while another prompt follows, and goes when none is left", async () => {
    wire.screen = marks("Alpha");
    await showCached({ request: { ...CHOICE } }, "omp");
    wire.screen = marks("Beta");
    await press("Enter");
    expect(cached()).toBe(true);
    await pass(SETTLE_MS);
    wire.screen = RUNS;
    await press("Enter");
    expect(cached()).toBe(false);
  });
});

describe("a press that was not meant for this question", () => {
  it("counts for nothing until the answers have stood still", async () => {
    const { change } = await show(rowOf());
    wire.screen = NEXT;
    change(rowOf({ blocked_since_unix: 101 }));
    await pass();
    expect(off("1")).toBe(false);
    await pass(SETTLE_MS - 100);
    await press("1");
    expect(wire.sent).toEqual([]);
    await pass(100);
    await press("1");
    expect(wire.sent).toHaveLength(1);
  });

  it("nor when another terminal's answers have just gone from above it", async () => {
    const other = joinHub(
      [mkTerm("b")],
      [mkLive("s-b", { term: "b", blocked: true, blocked_since_unix: 100, request: { ...REQUEST } })],
      { labels: { b: "Other" }, pins: new Set() },
    )[0];
    const both = (above: boolean) => (
      <QueryClientProvider client={client}>
        {above ? <TermAnswer row={other} place="row" /> : null}
        <TermAnswer row={rowOf()} place="row" />
      </QueryClientProvider>
    );
    const view = render(both(true));
    await pass();
    await pass();
    await pass(SETTLE_MS);
    view.rerender(both(false));
    await press("1");
    expect(wire.sent).toEqual([]);
    await pass(SETTLE_MS);
    await press("1");
    expect(wire.sent).toHaveLength(1);
  });

  it("the repeats of a held key press nothing", async () => {
    await show(rowOf());
    expect(fireEvent.keyDown(key("1"), { key: "Enter", repeat: true })).toBe(false);
    expect(fireEvent.keyDown(key("1"), { key: "Enter" })).toBe(true);
  });
});

describe("what the daemon refuses", () => {
  it.each([
    [PROMPT_CHANGED_TYPE, STALE_PROMPT_COPY],
    [SCREEN_UNREAD_TYPE, UNREAD_COPY],
    [PROMPT_ABRIDGED_TYPE, ABRIDGED_COPY],
    [JUST_TYPED_TYPE, JUST_TYPED_COPY],
  ])("%s: it says so, reads the rows and the screen again, and that prompt can be answered", async (type, copy) => {
    const again = vi.spyOn(client, "invalidateQueries");
    await show(rowOf());
    wire.keys.push({ status: 409, body: { type, detail: "refused" } });
    wire.screen = NEXT;
    await press("1");
    expect(said.err).toHaveBeenCalledExactlyOnceWith(copy);
    expect(again).toHaveBeenCalledWith({ queryKey: LIVE_SESSIONS_KEY });
    expect(screen.getByTestId("answer-screen").textContent).toContain("Remove it?");
    // A toast goes by itself: the card keeps saying that the press was for another question, until the next one.
    expect(note()).toBe(type === PROMPT_CHANGED_TYPE ? STALE_PROMPT_COPY : "");
    expect(STALE_PROMPT_COPY).toContain("Nothing was sent.");
    await pass(SETTLE_MS);
    await press("1");
    expect(wire.sent.map((s) => (s.body as { prompt: string }).prompt)).toEqual([tokenOf(YES_NO), tokenOf(NEXT)]);
  });

  it("answered already: no error, it says so once, and the question goes from the page", async () => {
    const row = rowOf();
    client.setQueryData(LIVE_SESSIONS_KEY, [row.live]);
    await show(row);
    wire.keys.push({ status: 409, body: { type: PROMPT_ANSWERED_TYPE, detail: "refused" } });
    await press("1");
    expect(said.err).not.toHaveBeenCalled();
    expect(said.info).toHaveBeenCalledExactlyOnceWith(ANSWERED_COPY);
    expect(client.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)?.[0].blocked).toBe(false);
  });

  it("any other refusal is shown in the daemon's words, and the answer can be given again", async () => {
    wire.keys.push({ status: 409, body: { type: "urn:kb:errors:terminal-conflict", detail: "the pane is busy" } });
    await show(rowOf());
    await press("1");
    expect(said.err).toHaveBeenCalledExactlyOnceWith("the pane is busy");
    await press("1");
    expect(wire.sent).toHaveLength(2);
  });
});

describe("a terminal the Dispatch board answers for", () => {
  const act_ = (over: Partial<DispatchAct>): Partial<DispatchAct> => ({
    seq: 1,
    id: "d-1",
    kind: "send",
    parent: null,
    state: "queued",
    actor: { label: "claimed", kind: "session", id: "s-other", harness: "omp", strength: "claimed" },
    ...over,
  });

  const perm = (over: Partial<DispatchAct> = {}): Partial<DispatchAct> =>
    act_({
      kind: "answer",
      state: "pending-operator",
      actor: { label: "claimed", kind: "session", id: "s-a", harness: "claude", strength: "claimed" },
      to: { session_id: "s-a", harness: "claude", cwd_basename: "demo" },
      answers: { tool: "Bash", args_sha: "sha-1", args_scrubbed: "cargo test" },
      ...over,
    });

  it("shows no answers while an open act is addressed to it", async () => {
    wire.acts = [act_({ to: { session_id: "s-a", harness: "claude", cwd_basename: "" } })];
    await show(rowOf());
    expect(panel()).toBeNull();
    expect(wire.reads).toEqual([]);
  });

  it("its permission request has the same card, whole, and is answered on the board: the screen is not read, no key is sent", async () => {
    wire.acts = [perm({ shown_text: "cargo test\nrm -rf build", cwd: "/w/demo" })];
    await show(rowOf());
    expect(screen.getByTestId("answer-question").textContent).toBe("Claude wants to run a command, in the project folder demo.");
    expect(screen.getByTestId("answer-screen").textContent).toBe("cargo test\nrm -rf build");
    expect(screen.getByTestId("perm-act").dataset.act).toBe("delete");
    expect(screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual(["Allow once, Build", "Deny, Build"]);
    await press("allow");
    expect(wire.sent).toEqual([{ url: "/api/dispatch/d-1/perm-decision", body: { decision: "allow", tool: "Bash", args_sha: "sha-1" } }]);
    expect(note()).toBe(SENT_COPY);
    // Once.
    await press("deny");
    expect(wire.sent).toHaveLength(1);
    expect(wire.reads).toEqual([]);
  });

  it("a request that changed: nothing is sent, the card says so, and goes on saying it beside the new one", async () => {
    wire.acts = [perm()];
    await show(rowOf());
    wire.keys.push({ status: 409, body: { type: "urn:kb:errors:stale-block", detail: "d-1 is no longer the request you saw: the tool or arguments changed" } });
    await press("allow");
    expect(note()).toBe(STALE_PROMPT_COPY);
    wire.acts = [perm({ id: "d-2", answers: { tool: "Bash", args_sha: "sha-2", args_scrubbed: "cargo doc" } })];
    await act(async () => void (await client.invalidateQueries({ queryKey: ["dispatch"] })));
    await pass();
    expect(screen.getByTestId("answer-screen").textContent).toBe("cargo doc");
    expect(note()).toBe(STALE_PROMPT_COPY);
    // The new card has just taken the old one's place.
    await press("allow");
    expect(wire.sent).toHaveLength(1);
    await pass(SETTLE_MS);
    await press("allow");
    expect(wire.sent[1]).toEqual({ url: "/api/dispatch/d-2/perm-decision", body: { decision: "allow", tool: "Bash", args_sha: "sha-2" } });
  });

  it("a request that was answered elsewhere says so, and that nothing was sent", async () => {
    queryClient.setQueryData(LIVE_SESSIONS_KEY, []);
    wire.acts = [perm()];
    await show(rowOf());
    wire.keys.push({ status: 409, body: { type: "urn:kb:errors:stale-block", detail: "d-1 is no longer the request you saw: it was answered or closed" } });
    await press("deny");
    expect(said.info).toHaveBeenCalledExactlyOnceWith("Already answered. Nothing was sent.");
    expect(note()).toBe("Already answered. Nothing was sent.");
    queryClient.clear();
  });

  it("a part that kb hid cannot be allowed here either", async () => {
    wire.acts = [perm({ text_redacted: true, consent_note: "kb hid part of this call." })];
    await show(rowOf());
    expect(off("allow")).toBe(true);
    await press("allow");
    expect(wire.sent).toEqual([]);
    expect(screen.getByTestId("perm-consent").textContent).toBe("kb hid part of this call.");
  });

  it("nor while that is not known; an act for another session does not count", async () => {
    let open = (): void => undefined;
    wire.dispatchHeld = new Promise<void>((r) => (open = r));
    wire.acts = [act_({ to: { session_id: "s-other", harness: "claude", cwd_basename: "" } })];
    await show(rowOf());
    expect(panel()).toBeNull();
    open();
    await pass();
    await pass();
    expect(panel()).not.toBeNull();
  });
});

describe("focus and clicks", () => {
  it("the key that was pressed keeps the keyboard; when the question goes it is on the row's link", async () => {
    const { change } = await show(rowOf());
    act(() => key("1").focus());
    await press("1");
    expect(document.activeElement).toBe(key("1"));
    change(rowOf({ blocked: false }));
    await pass();
    expect(panel()).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("link", { name: "open" }));
  });

  it("so it is when the keys go and the panel stays", async () => {
    const { change } = await show(rowOf());
    act(() => key("1").focus());
    wire.screen = RUNS;
    change(rowOf({ blocked_since_unix: 101 }));
    await pass();
    await pass();
    expect(panel()).not.toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("link", { name: "open" }));
  });

  it("tells its owner while it shows", async () => {
    const onShown = vi.fn();
    const { change } = await show(rowOf(), { onShown });
    expect(onShown.mock.calls).toEqual([[true]]);
    change(rowOf({ blocked: false }));
    expect(onShown.mock.calls).toEqual([[true], [false]]);
  });
});
