// @vitest-environment jsdom
// Send when done: what a marked message says, what can be decided about it, and what cannot wait.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactElement } from "react";
import type { WhenDone } from "../../api/generated/WhenDone";
import type { PromptItem } from "./promptsApi";
import { WhenDoneBar, WhenDoneNotSent } from "./WhenDoneBar";
import { cannotWait, inTurn, whenDoneNote } from "./whenDone";

interface Call {
  method: string;
  path: string;
  body: unknown;
  ifMatch: string | null;
}
let calls: Call[];
let rev: number;
let items: PromptItem[];
let qc: QueryClient;

const marked = (id: string, text: string, mark: Partial<WhenDone> = {}): PromptItem => ({
  id,
  text,
  created_at: 1,
  done_at: null,
  order: 0,
  when_done: { term_id: "t1", session_id: "sid-1", armed_at: 1, state: "armed", ...mark },
});

const answer = (status: number, body: unknown): Response =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

beforeEach(() => {
  calls = [];
  rev = 3;
  items = [];
  qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? "GET";
      const path = url.slice(url.indexOf("/api/"));
      const body: unknown = typeof init?.body === "string" ? JSON.parse(init.body) : null;
      const ifMatch = ((init?.headers ?? {}) as Record<string, string>)["If-Match"] ?? null;
      calls.push({ method, path, body, ifMatch });
      if (path === "/api/term-prompts") {
        return answer(200, { items: items.filter((i) => i.when_done).map((item) => ({ project: "demo", rev, item })) });
      }
      if (method === "GET") return answer(200, { project: "demo", rev, items });
      if (method === "PATCH" && ifMatch !== `"${rev}"`) {
        return answer(412, { type: "urn:kb:errors:prompts-stale", title: "Precondition Failed", detail: "changed", rev });
      }
      const id = path.split("/")[4];
      const patch = body as { done?: boolean } | null;
      items = items.map((i) => {
        if (i.id !== id) return i;
        const { when_done: _taken, ...rest } = i;
        return { ...rest, done_at: method === "POST" || patch?.done === true ? 9 : null };
      });
      rev += 1;
      return answer(200, { project: "demo", rev, items });
    }),
  );
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const show = (ui: ReactElement) => render(<QueryClientProvider client={qc}>{ui}</QueryClientProvider>);
const changes = (): Call[] => calls.filter((c) => c.method !== "GET");

describe("the messages of a terminal", () => {
  it("reads nothing for a terminal without one", () => {
    show(<WhenDoneBar termId="t1" count={undefined} place="foot" />);
    expect(screen.queryByTestId("when-done")).toBeNull();
    expect(calls).toHaveLength(0);
  });

  it("shows the next one of this terminal, and all of them on request", async () => {
    items = [marked("q_2", "second", { armed_at: 20 }), marked("q_9", "elsewhere", { term_id: "t2" }), marked("q_1", "first\nline two", { armed_at: 10 })];
    show(<WhenDoneBar termId="t1" count={2} place="foot" />);
    expect((await screen.findByTestId("when-done-text")).textContent).toBe("first line two");
    fireEvent.click(screen.getByTestId("when-done-all"));
    expect(screen.getAllByTestId("when-done-text").map((e) => e.textContent)).toEqual(["first line two", "second"]);
  });

  it("a turn that failed stands before them, with the switch to go on by itself", async () => {
    const stop = { why: "limit" as const, at_unix: 1, tries: 0 };
    const { rerender } = show(<WhenDoneBar termId="t1" count={undefined} goOn={{ on: false, stop }} place="foot" />);
    expect(screen.getByTestId("term-stopped").textContent).toContain("The limit of the plan is reached.");
    fireEvent.click(screen.getByTestId("go-on-on"));
    await waitFor(() => expect(calls.map((c) => [c.method, c.path])).toEqual([["PUT", "/api/terms/t1/go-on"]]));
    const next = { ...stop, next_unix: 4_000_000_000 };
    rerender(
      <QueryClientProvider client={qc}>
        <WhenDoneBar termId="t1" count={undefined} goOn={{ on: true, stop: next }} place="foot" />
      </QueryClientProvider>,
    );
    fireEvent.click(await screen.findByTestId("go-on-off"));
    await waitFor(() => expect(calls.map((c) => c.method)).toEqual(["PUT", "DELETE"]));
  });

  it("Send now asks the daemon to send it, and never writes to the terminal itself", async () => {
    items = [marked("q_1", "go on")];
    show(<WhenDoneBar termId="t1" count={1} place="over" />);
    fireEvent.click(await screen.findByTestId("when-done-now"));
    await waitFor(() => expect(screen.queryByTestId("when-done")).toBeNull());
    expect(changes().map((c) => [c.method, c.path])).toEqual([["POST", "/api/term-prompts/demo/q_1/send"]]);
  });

  it("Cancel takes the mark off, also when the queue moved on meanwhile", async () => {
    items = [marked("q_1", "go on")];
    show(<WhenDoneBar termId="t1" count={1} place="foot" />);
    const cancel = await screen.findByTestId("when-done-keep");
    rev = 8;
    fireEvent.click(cancel);
    await waitFor(() => expect(screen.queryByTestId("when-done")).toBeNull());
    expect(changes().map((c) => [c.body, c.ifMatch])).toEqual([
      [{ disarm: true }, '"3"'],
      [{ disarm: true }, '"8"'],
    ]);
    expect(items[0]?.text).toBe("go on");
  });

  it("a cancel that comes too late does not touch what may have been sent", async () => {
    items = [marked("q_1", "go on")];
    show(<WhenDoneBar termId="t1" count={1} place="foot" />);
    const cancel = await screen.findByTestId("when-done-keep");
    rev = 8;
    items = [marked("q_1", "go on", { state: "unsure" })];
    fireEvent.click(cancel);
    await waitFor(() => expect(screen.getByTestId("when-done-mark").dataset.state).toBe("unsure"));
    expect(changes()).toHaveLength(1);
    expect(screen.queryByTestId("when-done-now")).toBeNull();
  });

  it("what may have been sent is settled by the operator", async () => {
    items = [marked("q_1", "go on", { state: "unsure" })];
    show(<WhenDoneBar termId="t1" count={1} place="foot" />);
    fireEvent.click(await screen.findByTestId("when-done-sent"));
    await waitFor(() => expect(screen.queryByTestId("when-done")).toBeNull());
    expect(changes().map((c) => c.body)).toEqual([{ done: true }]);
  });
});

it("the messages that did not go are listed whatever terminal they were for, the waiting ones not", async () => {
  items = [marked("q_1", "waits"), marked("q_2", "stayed behind", { term_id: "gone", state: "ended", why: "closed" })];
  show(<WhenDoneNotSent />);
  const list = await screen.findByTestId("when-done-not-sent");
  expect(within(list).getAllByTestId("when-done-text").map((e) => e.textContent)).toEqual(["stayed behind"]);
  expect(within(list).getByTestId("when-done-note").textContent).toBe("Not sent: the terminal was closed.");
});

describe("the words", () => {
  it("every reason of a waiting and of an ended message has its own sentence", () => {
    const say = (state: WhenDone["state"], why?: WhenDone["why"]): string =>
      whenDoneNote({ term_id: "t", session_id: "s", armed_at: 1, state, ...(why !== undefined ? { why } : {}) });
    const waits = [undefined, "asks", "just-typed", "unsent", "other-text", "helpers", "unlinked", "no-turn-yet", "unreachable", "earlier"] as const;
    const ended = [undefined, "closed", "restarted", "paused", "other-session", "session-ended", "too-old", "refused"] as const;
    const all = [...waits.map((w) => say("armed", w)), ...ended.map((w) => say("ended", w)), say("unsure"), say("written"), say("sending")];
    expect(new Set(all).size).toBe(all.length);
  });

  it("what opens a menu or a list, or is too long, cannot wait", () => {
    expect(cannotWait("claude", "/compact", true)).toBeNull();
    expect(cannotWait("claude", "/model", true)).toContain("/model");
    expect(cannotWait("claude", "@src/main.rs", true)).not.toBeNull();
    expect(cannotWait("claude", "ä".repeat(4097), true)).not.toBeNull();
    expect(cannotWait("claude", "two\nlines", false)).not.toBeNull();
    expect(cannotWait("claude", "two\nlines", true)).toBeNull();
  });

  it("it is offered only during a turn", () => {
    const states = ["working", "stalled", "waiting", "cold", "finished", "presumed_ended"] as const;
    expect(states.filter((state) => inTurn({ state }))).toEqual(["working", "stalled"]);
    expect(inTurn(undefined)).toBe(false);
  });
});
