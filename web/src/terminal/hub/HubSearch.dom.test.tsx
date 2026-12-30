// @vitest-environment jsdom
//
// SEARCH - the field that searches the terminals and the past conversations: when it asks, what each
// answer says, where a hit leads, that neither half waits for or hides the other, and that the text
// stays in the page's memory.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import type { TermSearchPastReply } from "../../api/generated/TermSearchPastReply";
import type { TermSearchPastSession } from "../../api/generated/TermSearchPastSession";
import type { TermSearchReply } from "../../api/generated/TermSearchReply";
import type { TermRow } from "../../api/terms";
import { takeFind } from "../findOffer";
import { mkWay, ORIGIN_WORDS } from "../../lib/sessionWays.testutil";
import { HubSearch, forgetSearch } from "./HubSearch";
import { joinHub } from "./termHub";

const term = (id: string, o: Partial<TermRow> = {}): TermRow => ({
  id,
  harness: "claude",
  cwd: "/w/alpha",
  started_unix: 100,
  resume_sid: null,
  pane_pid: 1,
  cols: 80,
  rows: 24,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  session_id: null,
  ...o,
});
// The page's order: "second" stands before "first" here, whatever the answer's order is.
const ROWS = joinHub([term("t2", { label: "second", state: "working" }), term("t1", { label: "first" })], [], {
  labels: {},
  pins: new Set<string>(),
});

const reply = (o: Partial<TermSearchReply> = {}): TermSearchReply => ({ terms: [], searched: 2, skipped: 0, ...o });
const FOUND = reply({
  terms: [
    { id: "t1", hits: [{ text: "the needle", from_end: 0 }], more: false },
    {
      id: "t2",
      hits: [
        { text: "<b>needle</b> & more", from_end: 1 },
        { text: "needle again", from_end: 40 },
      ],
      more: true,
    },
  ],
});

const session = (id: string, o: Partial<TermSearchPastSession> = {}): TermSearchPastSession => ({
  session_id: id,
  kb: "mem",
  title: `about ${id}`,
  project: "alpha",
  harness: "codex",
  ended_unix: Math.floor(Date.now() / 1000) - 3 * 86_400,
  open_term: null,
  lines: [{ turn: "t-0a1b2c3d4e5f", role: "user", text: "the needle", left_behind: false }],
  ...o,
});
const past = (sessions: TermSearchPastSession[], o: Partial<TermSearchPastReply> = {}): TermSearchPastReply => ({
  schema: "kb-term-search-past/1",
  sessions,
  runs: [],
  more: false,
  partial: false,
  ...o,
});

// What was asked of the terminals, and apart from it what was asked of the past.
let bodies: unknown[];
let signals: AbortSignal[];
let answers: Array<(r: Response) => void>;
let pastAsked: Array<{ body: unknown; signal: AbortSignal; answer: (r: Response) => void }>;
const json = (status: number, body: unknown): Response =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
/** Let an answer be read and shown. */
const tick = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));
const answer = async (status: number, body: unknown): Promise<void> => {
  await act(async () => {
    answers.shift()!(json(status, body));
    await tick();
  });
};

/** Answer the newest request to the past. */
const answerPast = async (status: number, body: unknown): Promise<void> => {
  await act(async () => {
    pastAsked[pastAsked.length - 1].answer(json(status, body));
    await tick();
  });
};

function Where() {
  const l = useLocation();
  return <div data-testid="where">{JSON.stringify([l.pathname, l.search, l.state])}</div>;
}

function mount(rows = ROWS, url = "/terminals", busy?: ReadonlyMap<string, "outside" | "inside">) {
  return render(
    <MemoryRouter initialEntries={[url]}>
      <Routes>
        <Route path="/terminals" element={<HubSearch rows={rows} busy={busy} />} />
        <Route path="/terminals/:id" element={<Where />} />
      </Routes>
    </MemoryRouter>,
  );
}
const input = () => screen.getByTestId<HTMLInputElement>("hub-search-input");
const note = () => screen.getByTestId("hub-search-note").textContent;
const pastNote = () => screen.getByTestId("hub-past-note").textContent;
const type = (text: string) => fireEvent.change(input(), { target: { value: text } });
const enter = () => fireEvent.submit(screen.getByRole("search"));

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
  bodies = [];
  signals = [];
  answers = [];
  pastAsked = [];
  vi.stubGlobal(
    "fetch",
    vi.fn((url: string, init: RequestInit) => {
      const body: unknown = JSON.parse(String(init.body));
      const signal = init.signal as AbortSignal;
      if (url === "/api/terms/search/past") {
        return new Promise<Response>((resolve) => pastAsked.push({ body, signal, answer: resolve }));
      }
      bodies.push(body);
      signals.push(signal);
      return new Promise<Response>((resolve) => answers.push(resolve));
    }),
  );
});
afterEach(() => {
  cleanup();
  forgetSearch();
  takeFind("t1");
  takeFind("t2");
  vi.unstubAllGlobals();
});

describe("the search over all terminals", () => {
  it("the last answer is there on the way back from a terminal, and gone once the field is emptied", async () => {
    const one = mount();
    type("needle");
    enter();
    await answer(200, FOUND);
    one.unmount();
    const two = mount();
    expect(input().value).toBe("needle");
    expect(screen.getAllByTestId("hub-search-hit")).toHaveLength(3);
    expect(bodies).toHaveLength(1);
    type("");
    expect(screen.queryByTestId("hub-search-hit")).toBeNull();
    two.unmount();
    mount();
    expect(input().value).toBe("");
    expect(note()).toBe("");
  });

  it("asks on Enter, not on a key, and not for less than two characters", async () => {
    mount();
    type("needle");
    expect(bodies).toEqual([]);
    type(" n ");
    enter();
    expect(bodies).toEqual([]);
    expect(note()).toBe("Type at least 2 characters.");
    type("  needle ");
    enter();
    expect(bodies).toEqual([{ text: "needle" }]);
    expect(note()).toBe("Searching…");
    // One at a time: a second Enter waits for the answer.
    enter();
    expect(bodies).toHaveLength(1);
    await answer(200, reply());
    await waitFor(() => expect(note()).toBe("Nothing found."));
    enter();
    expect(bodies).toHaveLength(2);
  });

  it("groups the lines by terminal, in the page's order, with the name and the state, as plain text", async () => {
    mount();
    type("needle");
    enter();
    await answer(200, FOUND);
    await waitFor(() => expect(note()).toBe("Found in 2 terminals."));
    const groups = screen.getAllByTestId("hub-search-term");
    expect(groups.map((g) => g.dataset.term)).toEqual(["t2", "t1"]);
    const second = within(groups[0]);
    expect(second.getByRole("heading", { name: "second working" })).toBeTruthy();
    expect(second.getByTestId("run-badge").getAttribute("data-run")).toBe("working");
    expect(second.getAllByTestId("hub-search-hit").map((h) => h.textContent)).toEqual([
      "<b>needle</b> & more 1 line from the end",
      "needle again 40 lines from the end",
    ]);
    expect(groups[0].querySelector("b")).toBeNull();
    expect(second.getByText("Older lines hold it too.")).toBeTruthy();
    expect(within(groups[1]).getByTestId("hub-search-hit").textContent).toBe("the needle last line");
    expect(within(groups[1]).queryByText("Older lines hold it too.")).toBeNull();
  });

  it("a hit opens its terminal and hands its Find the text, which is in no address, entry or storage", async () => {
    mount();
    type("needle");
    enter();
    await answer(200, FOUND);
    const hit = (await screen.findAllByTestId("hub-search-hit"))[0];
    expect(hit.getAttribute("href")).toBe("/terminals/t2");
    // A click that opens another tab hands nothing over.
    fireEvent.click(hit, { ctrlKey: true });
    expect(takeFind("t2")).toBeNull();
    fireEvent.click(hit);
    expect(screen.getByTestId("where").textContent).toBe('["/terminals/t2","",{"fromHub":true,"depth":1}]');
    expect(takeFind("t2")).toBe("needle");
    expect(JSON.stringify([{ ...localStorage }, { ...sessionStorage }])).not.toContain("needle");
  });

  it("marks the first match of a line, and hands Find the match as the line spells it", async () => {
    mount();
    type("i\u0307 NEEDLE");
    enter();
    // The dotted capital is one character here and two in lower case.
    const line = "\u0130\u0130 <i> \u0130 Needle, \u0130 needle";
    await answer(200, reply({ terms: [{ id: "t1", hits: [{ text: line, from_end: 0 }, { text: "no such text", from_end: 1 }], more: false }] }));
    const hits = await screen.findAllByTestId("hub-search-hit");
    expect([...hits[0].querySelectorAll("mark")].map((m) => m.textContent)).toEqual(["\u0130 Needle"]);
    expect(hits[0].textContent).toBe(`${line} last line`);
    // A line the page cannot place the match in is shown as it came.
    expect(hits[1].querySelector("mark")).toBeNull();
    expect(hits[1].textContent).toBe("no such text 1 line from the end");
    fireEvent.click(hits[0]);
    expect(takeFind("t1")).toBe("\u0130 Needle");
  });

  it("a terminal the list does not show goes by its id", async () => {
    mount();
    type("needle");
    enter();
    await answer(200, reply({ terms: [{ id: "t9", hits: [{ text: "needle", from_end: 0 }], more: false }] }));
    const group = await screen.findByTestId("hub-search-term");
    expect(within(group).getByRole("heading").textContent?.trim()).toBe("t9");
  });

  it.each([
    ["nothing found, and not everything searched", 200, reply({ skipped: 1 }), "Nothing found. Not finished: 1 terminal not searched."],
    ["found, and not everything searched", 200, { ...FOUND, skipped: 3 }, "Found in 2 terminals. Not finished: 3 terminals not searched."],
    [
      "an older runner",
      409,
      { type: "urn:kb:errors:terminal-runner-too-old", detail: "x" },
      "Search is not supported by this kb-term. Update it on the host.",
    ],
    [
      "another search",
      409,
      { type: "urn:kb:errors:terminal-conflict", detail: "x" },
      "Another search is running. Try again in a moment.",
    ],
    ["no runner", 503, { type: "urn:kb:errors:terminal-runner-unavailable" }, "The search did not work. Try again."],
  ])("says it in words: %s", async (_name, status, body, words) => {
    mount();
    type("needle");
    enter();
    await answer(status, body);
    await waitFor(() => expect(note()).toBe(words));
    expect(screen.getByTestId("hub-search-note").getAttribute("role")).toBe("status");
  });

  it("ends its request when the page goes away", () => {
    const { unmount } = mount();
    type("needle");
    enter();
    expect(signals[0].aborted).toBe(false);
    unmount();
    expect(signals[0].aborted).toBe(true);
  });
});

describe("the past conversations under the terminals", () => {
  it("are asked for together with the terminals, and each half is shown as soon as it is there", async () => {
    mount();
    expect(screen.queryByRole("heading")).toBeNull();
    type(" needle ");
    enter();
    expect(bodies).toEqual([{ text: "needle" }]);
    expect(pastAsked.map((p) => p.body)).toEqual([{ text: "needle" }]);
    expect(screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent)).toEqual(["Open terminals", "Past conversations"]);
    expect(pastNote()).toBe("Searching past conversations…");

    await answerPast(200, past([session("s1")]));
    expect(pastNote()).toBe("Found in 1 past conversation.");
    expect(screen.getAllByTestId("hub-past-session")).toHaveLength(1);
    expect(note()).toBe("Searching…");
    await answer(200, FOUND);
    expect(note()).toBe("Found in 2 terminals.");
    // The terminals stand first, so Tab reaches them first.
    const links = screen.getAllByRole("link").map((l) => l.dataset.testid);
    expect(links).toEqual([...Array(3).fill("hub-search-hit"), "hub-past-title", "hub-past-resume", "hub-past-line"]);
  });

  it("a conversation says what it is, and a line leads to its turn with the text marked", async () => {
    mount();
    type("NEEDLE");
    enter();
    await answerPast(
      200,
      past([
        session("s1", {
          lines: [
            { turn: "t-0a1b2c3d4e5f", role: "user", text: "<b>the needle</b>", left_behind: false },
            { turn: "t-111111111111", role: "assistant", text: "Needle found", left_behind: true },
            { turn: null, role: "tool", text: "no such text", left_behind: false },
          ],
        }),
        session("s2", { project: null, ended_unix: 0 }),
      ]),
    );
    const [one, two] = screen.getAllByTestId("hub-past-session");
    expect(within(one).getByTestId("hub-past-title").getAttribute("href")).toBe("/sessions/s1");
    expect(within(one).getByTestId("hub-past-facts").textContent).toBe("alpha · Codex · ended 3d ago");
    expect(within(two).getByTestId("hub-past-facts").textContent).toBe("Codex");
    const lines = within(one).getAllByTestId("hub-past-line");
    expect(lines.map((l) => l.getAttribute("href"))).toEqual([
      "/sessions/s1#t-0a1b2c3d4e5f",
      "/sessions/s1#t-111111111111",
      "/sessions/s1",
    ]);
    expect(lines.map((l) => l.textContent)).toEqual(["<b>the needle</b> you", "Needle found agent · left behind", "no such text tool"]);
    expect([...one.querySelectorAll("mark")].map((m) => m.textContent)).toEqual(["needle", "Needle"]);
    expect(one.querySelector("b")).toBeNull();
  });

  it("a line of a helper says so and leads to the page that has it", async () => {
    mount();
    type("needle");
    enter();
    await answerPast(
      200,
      past([
        session("s1", {
          lines: [
            { turn: "t-0a1b2c3d4e5f", session_id: "kid", role: "helper", text: "find a needle", left_behind: false },
            { turn: "t-222222222222", helper_agent: "a1", helper: "look around", role: "helper", text: "a needle beside it", left_behind: false },
            { turn: "t-111111111111", role: "kb", text: "Goal: the needle", left_behind: false },
          ],
        }),
      ]),
    );
    const lines = screen.getAllByTestId("hub-past-line");
    expect(lines.map((l) => l.getAttribute("href"))).toEqual([
      "/sessions/kid#t-0a1b2c3d4e5f",
      "/sessions/s1?agent=a1#t-222222222222",
      "/sessions/s1#t-111111111111",
    ]);
    expect(lines.map((l) => l.textContent)).toEqual(["find a needle helper", "a needle beside it helper", "Goal: the needle kb"]);
  });

  it("a conversation with two ways is one result, and the other way stands right below it with its own lines", async () => {
    mount();
    type("needle");
    enter();
    const line = (text: string) => ({ turn: "t-222222222222", role: "user" as const, text, left_behind: false });
    await answerPast(200, past([session("s1", { ways: [session("s1b", { lines: [line("needle of the copy")], origin: mkWay() })] }), session("s2")]));
    // Two conversations, three places that hold the text.
    expect(pastNote()).toBe("Found in 2 past conversations.");
    const shown = screen.getAllByTestId("hub-past-session");
    expect(shown.map((s) => s.dataset.session)).toEqual(["s1", "s1b", "s2"]);
    expect(shown.map((s) => within(s).getByTestId("hub-past-facts").textContent)).toEqual([
      "alpha · Codex · ended 3d ago",
      `Codex · ${ORIGIN_WORDS} · ended 3d ago`,
      "alpha · Codex · ended 3d ago",
    ]);
    expect(within(shown[1]).getByTestId("hub-past-line").textContent).toBe("needle of the copy you");
    expect(within(shown[1]).getByTestId("hub-past-resume").getAttribute("href")).toContain("resume=s1b");
  });

  it("Go on opens the launcher with the session and keeps the filter; an open one leads to its terminal instead", async () => {
    const rows = joinHub(
      [
        term("t1", { label: "first" }),
        term("t2", { label: "second", session_id: "opened-since" }),
        term("t3", { label: "third", pane_dead: true }),
      ],
      [],
      { labels: {}, pins: new Set<string>() },
    );
    mount(rows, "/terminals?harness=omp");
    type("needle");
    enter();
    await answerPast(
      200,
      past([
        session("gone"),
        session("runs", { open_term: "t1" }),
        session("opened-since"),
        session("ended-since", { open_term: "t3" }),
        session("not-listed", { open_term: "t9" }),
        session("-no token"),
      ]),
    );
    const doors = screen.getAllByTestId("hub-past-session").map((s) => {
      const door = within(s).queryByTestId("hub-past-resume") ?? within(s).queryByTestId("hub-past-open");
      return [s.dataset.session, door?.textContent, door?.getAttribute("href")];
    });
    expect(doors).toEqual([
      ["gone", "Go on", "/terminals?harness=omp&launch=1&resume=gone"],
      ["runs", "Open in first", "/terminals/t1"],
      ["opened-since", "Open in second", "/terminals/t2"],
      ["ended-since", "Go on", "/terminals?harness=omp&launch=1&resume=ended-since"],
      ["not-listed", "Open in t9", "/terminals/t9"],
      ["-no token", undefined, undefined],
    ]);
    expect(screen.getByRole("link", { name: "Go on with about gone" })).toBeTruthy();
    // One that runs has not ended.
    expect(screen.getAllByTestId("hub-past-facts")[1].textContent).toBe("alpha · Codex");
    fireEvent.click(screen.getByText("Open in first"));
    expect(screen.getByTestId("where").textContent).toBe('["/terminals/t1","",{"fromHub":true,"depth":1}]');
  });

  it("runs that worked by themselves are one closed line under your own conversations, and their first message is the brief", async () => {
    mount();
    type("needle");
    enter();
    const run = session("r1", {
      run: "recorded",
      started_by: "s0",
      lines: [{ turn: "t-0a1b2c3d4e5f", role: "brief", text: "find the needle", left_behind: false }],
    });
    await answerPast(200, past([session("s1"), session("s2", { run: "guess" })], { runs: [run, session("r2", { run: "recorded", lines: [] })] }));
    const ids = () => screen.getAllByTestId("hub-past-session").map((s) => s.dataset.session);
    expect(ids()).toEqual(["s1", "s2"]);
    const line = screen.getByRole("button", { name: "2 runs that worked by themselves" });
    expect(line.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(line);
    expect(ids()).toEqual(["s1", "s2", "r1", "r2"]);
    const [, maybe, first, second] = screen.getAllByTestId("hub-past-session").map((s) => within(s));
    expect(first.getByTestId("hub-past-facts").textContent).toMatch(/^alpha · Codex · started by an agent/);
    expect(first.getByTestId("hub-past-line").textContent).toMatch(/ brief$/);
    expect(maybe.getByTestId("hub-past-facts").textContent).toContain("maybe started by an agent");
    expect(second.getByTestId("hub-past-facts").textContent).toContain("ran by itself");
    fireEvent.click(line);
    expect(ids()).toEqual(["s1", "s2"]);
  });

  it("runs are open when nothing else was found, and a daemon that does not tell them apart has no such line", async () => {
    mount();
    type("needle");
    enter();
    await answerPast(200, past([], { runs: [session("r1", { run: "recorded" })] }));
    expect(screen.getByTestId("hub-past-runs").getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("hub-past-facts").textContent).toContain("ran by itself");
    cleanup();
    forgetSearch();
    mount();
    type("needle");
    enter();
    await answerPast(200, { ...past([session("s1")]), runs: undefined });
    expect(screen.getAllByTestId("hub-past-session")).toHaveLength(1);
    expect(screen.queryByTestId("hub-past-runs")).toBeNull();
  });

  it.each([
    ["nothing", 200, past([]), "Nothing found in past conversations."],
    ["only runs", 200, past([], { runs: [session("r1", { run: "recorded" })] }), "Found only in runs that worked by themselves."],
    [
      "not all of them in time",
      200,
      past([session("s1"), session("s2", { lines: [] })], { partial: true }),
      "Found in 1 past conversation. Not finished: 1 past conversation not read in time.",
    ],
    [
      "a part that could not be searched",
      200,
      past([], { partial: true }),
      "Nothing found in past conversations. Not finished: some could not be searched.",
    ],
    [
      "more than were read",
      200,
      past([session("s1"), session("s2")], { more: true }),
      "Found in 2 past conversations. There may be more: only the best matches were read.",
    ],
    ["a daemon without it", 404, { status: 404 }, "This kb cannot search past conversations yet. Update it on the host."],
    ["a failure", 500, { status: 500 }, "The search in past conversations did not work. Try again."],
  ])("says it in words, and the terminals are untouched by it: %s", async (_name, status, body, words) => {
    mount();
    type("needle");
    enter();
    await answerPast(status, body);
    expect(pastNote()).toBe(words);
    expect(screen.getByTestId("hub-past-note").getAttribute("role")).toBe("status");
    await answer(200, FOUND);
    expect(note()).toBe("Found in 2 terminals.");
    expect(screen.getAllByTestId("hub-search-hit")).toHaveLength(3);
  });

  it("one that runs elsewhere says so, and offers no second copy", async () => {
    mount(ROWS, "/terminals", new Map([["out", "outside"], ["help", "inside"]]));
    type("needle");
    enter();
    await answerPast(200, past([session("out"), session("help"), session("gone")]));
    const [out, help, gone] = screen.getAllByTestId("hub-past-session").map((s) => within(s));
    expect(out.getByTestId("running-elsewhere").textContent).toBe("running outside kb");
    expect(help.getByTestId("running-elsewhere").textContent).toBe("running inside a terminal");
    expect(out.queryByTestId("hub-past-resume")).toBeNull();
    expect(out.getByTestId("hub-past-facts").textContent).toBe("alpha · Codex");
    expect(gone.getByTestId("hub-past-resume")).toBeTruthy();
  });

  it("one that is found by the name a person gave it counts as found, and says why", async () => {
    mount();
    type("needle");
    enter();
    await answerPast(200, past([session("s1", { title: "Needle work", by_name: true, lines: [] })]));
    expect(screen.getByTestId("hub-past-note").textContent).toBe("Found in 1 past conversation.");
    expect(within(screen.getByTestId("hub-past-session")).getByText("You gave it this name.")).toBeTruthy();
  });

  it("one that was not read says so and can still be opened and resumed", async () => {
    mount();
    type("needle");
    enter();
    await answerPast(200, past([session("s1", { lines: [] })], { partial: true }));
    const one = within(screen.getByTestId("hub-past-session"));
    expect(one.getByText("Not read in time. It may hold the text.")).toBeTruthy();
    expect(one.getByTestId("hub-past-title")).toBeTruthy();
    expect(one.getByTestId("hub-past-resume")).toBeTruthy();
  });

  it("are shown when the terminals cannot be searched", async () => {
    mount();
    type("needle");
    enter();
    await answer(409, { type: "urn:kb:errors:terminal-runner-too-old", detail: "x" });
    await answerPast(200, past([session("s1")]));
    expect(note()).toBe("Search is not supported by this kb-term. Update it on the host.");
    expect(screen.getAllByTestId("hub-past-line")).toHaveLength(1);
  });

  it("a new search ends the running one, whose late answer changes nothing", async () => {
    mount();
    type("needle");
    enter();
    await answer(200, reply());
    type("other");
    enter();
    expect(pastAsked.map((p) => p.signal.aborted)).toEqual([true, false]);
    await act(async () => {
      pastAsked[0].answer(json(200, past([session("late")])));
      await tick();
    });
    expect(pastNote()).toBe("Searching past conversations…");
    await answerPast(200, past([session("s2")]));
    expect(screen.getAllByTestId("hub-past-session").map((s) => s.dataset.session)).toEqual(["s2"]);
  });

  it("an emptied field ends the running one and clears both", async () => {
    mount();
    type("needle");
    enter();
    await answer(200, FOUND);
    type("");
    expect(pastAsked[0].signal.aborted).toBe(true);
    expect([note(), pastNote()]).toEqual(["", ""]);
    expect(screen.queryByRole("heading")).toBeNull();
  });

  it("are there on the way back, and one that was cut off says so", async () => {
    const first = mount();
    type("needle");
    enter();
    await answerPast(200, past([session("s1")]));
    first.unmount();
    expect(pastAsked[0].signal.aborted).toBe(true);
    const second = mount();
    expect(screen.getAllByTestId("hub-past-line")).toHaveLength(1);
    expect(screen.getAllByTestId("hub-past-line")[0].querySelector("mark")?.textContent).toBe("needle");
    expect(note()).toBe("The search in the open terminals stopped when you left this page. Search again.");
    enter();
    // The first one is for the request that was cut off.
    await answer(200, reply());
    expect(note()).toBe("Searching…");
    await answer(200, FOUND);
    second.unmount();
    mount();
    expect(note()).toBe("Found in 2 terminals.");
    expect(pastNote()).toBe("The search in past conversations stopped when you left this page. Search again.");
    expect(pastAsked).toHaveLength(2);
    expect(JSON.stringify([{ ...localStorage }, { ...sessionStorage }])).not.toContain("needle");
  });
});
