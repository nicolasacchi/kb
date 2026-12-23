// @vitest-environment jsdom
//
// Answer from the list, through the real panel, key map, client and screen store: only fetch is faked.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { DispatchAct } from "../../api/dispatch";
import type { BlockedRequest } from "../../api/generated/BlockedRequest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { TermRow } from "../../api/terms";
import { LIVE_SESSIONS_KEY } from "../../hooks/useLiveSessions";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { joinHub, type HubRow } from "../hub/termHub";
import { __resetPeek } from "../peek/peekStore";
import { STALE_PROMPT_COPY } from "../phone/ChoiceBar";
import { PROMPT_ANSWERED_TYPE, PROMPT_CHANGED_TYPE, SCREEN_UNREAD_TYPE, SELECTION_MOVED_TYPE } from "../phone/driveApi";
import {
  ANSWERED_COPY,
  ANSWER_LATE_MS,
  SCREEN_AGAIN_MS,
  TermAnswer,
  UNREAD_COPY,
  type TermAnswerProps,
} from "./TermAnswer";
import { MOVED_COPY } from "./answerModel";

const said = vi.hoisted(() => ({ err: vi.fn() }));
vi.mock("../../lib/toast", () => ({ toast: { err: said.err, ok: vi.fn(), info: vi.fn() } }));

const REQUEST = { kind: "permission", tool: "Bash", summary: "cargo test" } as const;
const PROMPT = "\u2500\u2500\u2500\u2500\n Do you want to proceed?\n \u276f 1. Yes\n   2. No\n";

const CHOICE = { kind: "question", question: "Which?", options: ["Alpha", "Beta"] } satisfies BlockedRequest;
/** The screen of that choice with one option marked. */
const marks = (label: string): Answer => ({
  status: 200,
  body: { text: `${CHOICE.options.map((o) => `${o === label ? " \u276f" : "  "} ${o}`).join("\n")}\n`, truncated: false },
});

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
  screen: { status: 200, body: { text: PROMPT, truncated: false } } as Answer,
  /** Null: dispatch is off. */
  acts: null as Array<Partial<DispatchAct>> | null,
  dispatchHeld: null as Promise<void> | null,
};

const reply = ({ status, body }: Answer): Response =>
  ({ ok: status < 400, status, statusText: "", json: async () => body }) as unknown as Response;

let client: QueryClient;

beforeEach(() => {
  vi.useFakeTimers();
  __resetPeek();
  Object.assign(wire, {
    sent: [],
    reads: [],
    keys: [],
    screen: { status: 200, body: { text: PROMPT, truncated: false } },
    acts: null,
    dispatchHeld: null,
  });
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  said.err.mockReset();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string, init?: RequestInit) => {
      if (input.startsWith("/api/dispatch")) {
        if (wire.dispatchHeld !== null) await wire.dispatchHeld;
        return wire.acts === null ? reply({ status: 404, body: null }) : reply({ status: 200, body: { items: wire.acts, next_cursor: null } });
      }
      if (input.endsWith("/read")) {
        wire.reads.push(input);
        return reply(wire.screen);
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
  __resetPeek();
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

function rowOf(live: Partial<LiveStatusRow> = {}, term: Partial<TermRow> = {}): HubRow {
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
  // Whether Dispatch holds it, then the screen.
  await pass();
  await pass();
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
  it("says it in words and shows the prompt on the screen, with the choice bar's keys for the harness", async () => {
    await show(rowOf());
    expect(screen.getByTestId("answer-question").textContent).toBe("PermissionBashcargo test");
    expect(screen.getByTestId("answer-screen").textContent).toBe(" Do you want to proceed?\n \u276f 1. Yes\n   2. No");
    for (const id of ["1", "2", "3", "4", "y", "n", "Esc"]) expect(key(id)).toBeTruthy();
    // Every option has its digit: nothing here depends on where the selection is.
    for (const id of ["Enter", "Up", "Down"]) expect(screen.queryByTestId(`answer-${id}`)).toBeNull();
    expect(screen.queryByTestId("answer-5")).toBeNull();
    fireEvent.click(key("more"));
    expect(key("5")).toBeTruthy();
    expect(wire.sent).toEqual([]);
  });

  it("the group, every key and the question are named with the terminal", async () => {
    await show(rowOf());
    const group = screen.getByRole("group", { name: "Answer Build" });
    const described = document.getElementById(group.getAttribute("aria-describedby") ?? "");
    expect(described?.textContent).toContain("cargo test");
    expect(screen.getByRole("button", { name: "Choose 1, Build" })).toBe(key("1"));
    expect(screen.getByRole("button", { name: "Escape, Build" })).toBe(key("Esc"));
    for (const b of screen.getAllByRole("button")) expect(b.getAttribute("aria-label")).toMatch(/, Build$/);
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
  it("the keys wait for the screen, which is read twice and then left alone", async () => {
    let open = (_a: Answer): void => undefined;
    const held = new Promise<Answer>((r) => (open = r));
    vi.mocked(fetch).mockImplementationOnce(async () => reply({ status: 404, body: null })); // dispatch is off
    vi.mocked(fetch).mockImplementationOnce(async () => reply(await held));
    await show(rowOf());
    expect(note()).toBe("Reading the screen…");
    expect(off("1")).toBe(true);
    await press("1");
    expect(wire.sent).toEqual([]);
    open(wire.screen);
    await pass();
    expect(off("1")).toBe(false);
    await pass(SCREEN_AGAIN_MS);
    expect(wire.reads).toEqual(["/api/terms/a/read"]);
    await pass(60_000);
    expect(wire.reads).toHaveLength(1);
  });

  it("a screen that cannot be read leaves no key, only the way to the terminal", async () => {
    wire.screen = { status: 503, body: { title: "Service Unavailable" } };
    await show(rowOf());
    expect(screen.queryAllByRole("button")).toEqual([]);
    expect(note()).toBe("The screen cannot be read. Open the terminal to answer.");
  });

  it("a new question waits for a new screen", async () => {
    const { change } = await show(rowOf());
    expect(off("1")).toBe(false);
    change(rowOf({ blocked_since_unix: 101, request: { ...REQUEST, summary: "rm -rf build" } }));
    expect(off("1")).toBe(true);
    expect(screen.queryByTestId("answer-screen")).toBeNull();
    await pass();
    expect(off("1")).toBe(false);
  });
});

describe("an answer", () => {
  it.each([
    ["claude", "2", ["2"]],
    ["claude", "Esc", ["Esc"]],
    ["omp", "deny", ["Esc"]],
  ])("%s, %s: the choice bar's keys, to its own terminal, with the question it is for", async (harness, id, keys) => {
    await show(rowOf({}, { harness }));
    await press(id);
    expect(wire.sent).toEqual([
      { url: "/api/terms/a/keys", body: { keys, expect: { session_id: "s-a", blocked_since_unix: 100, request: REQUEST } } },
    ]);
  });

  it("goes once: two presses in a row, and any press after it, send nothing more until the question changes", async () => {
    let done = (_a: Answer): void => undefined;
    wire.keys.push(new Promise<Answer>((r) => (done = r)));
    const { change } = await show(rowOf());
    fireEvent.click(key("1"));
    fireEvent.click(key("1"));
    fireEvent.click(key("2"));
    await pass();
    expect(wire.sent).toHaveLength(1);
    expect(note()).toBe("Sending…");
    done({ status: 200, body: {} });
    await pass();
    expect(note()).toBe("Answer sent.");
    await press("1");
    expect(wire.sent).toHaveLength(1);

    change(rowOf({ blocked_since_unix: 101 }));
    await pass();
    expect(note()).toBe("");
    await press("1");
    expect(wire.sent).toHaveLength(2);
    expect(wire.sent[1].body).toMatchObject({ expect: { blocked_since_unix: 101 } });
  });

  it("that changes nothing says so after a while and stays off", async () => {
    await show(rowOf());
    await press("1");
    await pass(ANSWER_LATE_MS);
    expect(note()).toBe("Answer sent, but it still waits. Open the terminal.");
    expect(off("1")).toBe(true);
  });

  it("Up and Down move the selection: the screen is read again and the keys stay on", async () => {
    wire.screen = marks("Alpha");
    await show(rowOf({ request: { ...CHOICE } }, { harness: "omp" }));
    await pass(SCREEN_AGAIN_MS);
    const before = wire.reads.length;
    wire.screen = marks("Beta");
    await press("Down");
    expect(wire.reads.length).toBe(before + 1);
    expect(screen.getByTestId("answer-screen").textContent).toBe("   Alpha\n \u276f Beta");
    expect(key("Enter").textContent).toBe("Beta");
    expect(off("Enter")).toBe(false);
    await press("Enter");
    expect(wire.sent.map((s) => (s.body as { keys: string[] }).keys)).toEqual([["Down"], ["Enter"]]);
    expect(wire.sent[1].body).toMatchObject({ expect: { marked: "Beta" } });
  });
});

describe("Enter takes what the program has marked", () => {
  const omp = () => rowOf({ request: { ...CHOICE } }, { harness: "omp" });

  it("so its button carries that option, and the answer names it", async () => {
    wire.screen = marks("Alpha");
    await show(omp());
    expect(screen.getByRole("button", { name: "Alpha, Build" })).toBe(key("Enter"));
    await press("Enter");
    await press("Enter");
    // Once, and nothing was asked of the server but that.
    expect(wire.sent).toEqual([
      {
        url: "/api/terms/a/keys",
        body: { keys: ["Enter"], expect: { session_id: "s-a", blocked_since_unix: 100, request: CHOICE, marked: "Alpha" } },
      },
    ]);
  });

  it("moved from another device: nothing went, the row shows where it is now and can answer that", async () => {
    wire.screen = marks("Alpha");
    await show(omp());
    wire.screen = marks("Beta");
    wire.keys.push({ status: 409, body: { type: SELECTION_MOVED_TYPE, detail: "moved" } });
    await press("Enter");
    expect(said.err).toHaveBeenCalledExactlyOnceWith(MOVED_COPY);
    expect(screen.getByTestId("answer-screen").textContent).toBe("   Alpha\n \u276f Beta");
    expect(key("Enter").textContent).toBe("Beta");
    expect(off("Enter")).toBe(false);
    await press("Enter");
    expect(wire.sent.map((s) => (s.body as { expect: { marked: string } }).expect.marked)).toEqual(["Alpha", "Beta"]);
  });

  it("the daemon could not read the screen: it says to open the terminal", async () => {
    wire.screen = marks("Alpha");
    await show(omp());
    wire.keys.push({ status: 409, body: { type: SCREEN_UNREAD_TYPE, detail: "unread" } });
    await press("Enter");
    expect(said.err).toHaveBeenCalledExactlyOnceWith(UNREAD_COPY);
  });

  it("no mark to be seen: no Enter, Up or Down, only the way to the terminal", async () => {
    wire.screen = { status: 200, body: { text: " Alpha\n Beta\n", truncated: false } };
    await show(omp());
    expect(screen.queryAllByRole("button")).toEqual([]);
    expect(note()).toBe("The selection cannot be seen here. Open the terminal to choose.");
  });

  it("another option marked between the press and the click gets nothing", async () => {
    wire.screen = marks("Alpha");
    await show(omp());
    fireEvent.pointerDown(key("Enter"));
    wire.screen = marks("Beta");
    await pass(SCREEN_AGAIN_MS);
    expect(key("Enter").textContent).toBe("Beta");
    fireEvent.click(key("Enter"), { detail: 1 });
    await pass();
    expect(wire.sent).toEqual([]);
    expect(said.err).toHaveBeenCalledExactlyOnceWith(STALE_PROMPT_COPY);
  });
});

describe("a question that is no longer there", () => {
  it("the daemon refuses: nothing went, it says so and the rows are read again", async () => {
    const again = vi.spyOn(client, "invalidateQueries");
    wire.keys.push({ status: 409, body: { type: PROMPT_CHANGED_TYPE, detail: "changed" } });
    const { change } = await show(rowOf());
    await press("1");
    expect(said.err).toHaveBeenCalledExactlyOnceWith(STALE_PROMPT_COPY);
    expect(again).toHaveBeenCalledWith({ queryKey: LIVE_SESSIONS_KEY });
    // The new question is there and can be answered.
    change(rowOf({ blocked_since_unix: 105, request: { ...REQUEST, summary: "rm -rf build" } }));
    await pass();
    expect(screen.getByTestId("answer-question").textContent).toContain("rm -rf build");
    expect(off("1")).toBe(false);
  });

  it("answered from another device: it says so and the keys stay off", async () => {
    wire.keys.push({ status: 409, body: { type: PROMPT_ANSWERED_TYPE, detail: "answered" } });
    await show(rowOf());
    await press("1");
    expect(said.err).toHaveBeenCalledExactlyOnceWith(ANSWERED_COPY);
    expect(off("1")).toBe(true);
  });

  it("a question that changes between the press and the click gets nothing", async () => {
    const { change } = await show(rowOf());
    fireEvent.pointerDown(key("1"));
    change(rowOf({ blocked_since_unix: 101 }));
    await pass();
    fireEvent.click(key("1"), { detail: 1 });
    await pass();
    expect(wire.sent).toEqual([]);
    expect(said.err).toHaveBeenCalledExactlyOnceWith(STALE_PROMPT_COPY);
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

  it.each([
    ["an open act is addressed to it", act_({ to: { session_id: "s-a", harness: "claude", cwd_basename: "" } })],
    [
      "its permission request waits on the board",
      act_({
        kind: "answer",
        state: "pending-operator",
        actor: { label: "claimed", kind: "session", id: "s-a", harness: "claude", strength: "claimed" },
        answers: { tool: "Bash", args_sha: "x", args_scrubbed: "cargo test" },
      }),
    ],
  ])("shows no answers: %s", async (_name, a) => {
    wire.acts = [a];
    await show(rowOf());
    expect(panel()).toBeNull();
    expect(wire.reads).toEqual([]);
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

  it("tells its owner while it shows", async () => {
    const onShown = vi.fn();
    const { change } = await show(rowOf(), { onShown });
    expect(onShown.mock.calls).toEqual([[true]]);
    change(rowOf({ blocked: false }));
    expect(onShown.mock.calls).toEqual([[true], [false]]);
  });
});
