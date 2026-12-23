// @vitest-environment jsdom
//
// SEARCH - the field that searches all terminals: when it asks, what each answer says, where a hit
// leads, and that the text stays in the page's memory.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import type { TermSearchReply } from "../../api/generated/TermSearchReply";
import type { TermRow } from "../../api/terms";
import { takeFind } from "../findOffer";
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

let bodies: unknown[];
let signals: AbortSignal[];
let answers: Array<(r: Response) => void>;
const json = (status: number, body: unknown): Response =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const answer = async (status: number, body: unknown): Promise<void> => {
  await act(async () => {
    answers.shift()!(json(status, body));
    await Promise.resolve();
  });
};

function Where() {
  const l = useLocation();
  return <div data-testid="where">{JSON.stringify([l.pathname, l.search, l.state])}</div>;
}

function mount() {
  return render(
    <MemoryRouter initialEntries={["/terminals"]}>
      <Routes>
        <Route path="/terminals" element={<HubSearch rows={ROWS} />} />
        <Route path="/terminals/:id" element={<Where />} />
      </Routes>
    </MemoryRouter>,
  );
}
const input = () => screen.getByTestId<HTMLInputElement>("hub-search-input");
const note = () => screen.getByTestId("hub-search-note").textContent;
const type = (text: string) => fireEvent.change(input(), { target: { value: text } });
const enter = () => fireEvent.submit(screen.getByRole("search"));

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
  bodies = [];
  signals = [];
  answers = [];
  vi.stubGlobal(
    "fetch",
    vi.fn((_url: string, init: RequestInit) => {
      bodies.push(JSON.parse(String(init.body)));
      signals.push(init.signal as AbortSignal);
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
