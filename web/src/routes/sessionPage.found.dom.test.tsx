// @vitest-environment jsdom
//
// TALKPLACE - from a line that a search found to the message, and back to the same results: a line of the
// conversation, of a later part of it, of a Claude Code helper (no page of its own) and of an omp helper (one of its
// own). The daemon is a stub; the results are links made as the pages with results make them.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { Link, MemoryRouter, Route, Routes, useLocation, useNavigate } from "react-router-dom";
import type { Turn } from "../api/generated/Turn";
import type { SessionRow } from "../api/sessions";
import SessionContextCard from "../components/reader/SessionContextCard";
import { useFoundDoor } from "../hooks/useFoundDoor";
import { forgetSaid, resultsEntry, wayBack } from "../lib/foundPlace";
import { forgetLastViews, returnTarget } from "../lib/lastGalleryUrl";
import { foundLineUrl, type LinePlace } from "../lib/sessionsUrl";
import { makeDaemon, stubDaemon, type FakeDaemon } from "../terminal/convview/subagentTurnsFixture.testutil";
import { mkTurn } from "../terminal/convview/convTurnsFixture.testutil";
import SessionPage from "./sessionPage";

const m = vi.hoisted(() => ({ phone: false }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => m.phone }));

const TURN = "t-000000000002";
const SEARCH = "/search?q=amber%20kettle&kb=demo";
const WORDS = "amber kettle";

const talk = (sid: string, over: object = {}) => ({
  id: `d-${sid}`,
  kb: "demo",
  artifact_id: `art-${sid}`,
  session_id: sid,
  started_at: 1_700_000_000,
  ended_at: 1_700_003_600,
  source_relative: `${sid}.html`,
  display_name: `talk ${sid}`,
  harness: "claude",
  checks: [],
  unnamed_edits: [],
  unnamed_edits_total: 0,
  memory_ids: [],
  ...over,
});

const off = { available: false, reason: "not read" };
const cardOf = (sid: string) => ({
  schema: "kb-session-card/1",
  session_id: sid,
  kb: "demo",
  artifact_id: `art-${sid}`,
  text: "",
  summary: { available: true, display_name: `talk ${sid}`, harness: "claude", active_secs: 1, started_at: 1, ended_at: 2, segment_chain: [sid], child_total: 0, resume: "" },
  outcome: { available: true, last_assistant_text: "Done.", checks: [] },
  files: off,
  decisions: off,
  commits: off,
  research: off,
  comments: off,
  readings: off,
  memory: off,
  live: off,
  slate: off,
  children: { ...off, total: 0, items: [] },
  terminal: { available: false, admitted: false, reason: "off" },
});

/** The sessions there are. A detail of null cannot be read. */
let talks: Record<string, object | null>;
let daemon: FakeDaemon;

const say = (n: number, role: Turn["role"], text: string): Turn => mkTurn(n, { role, items: [{ item: "Prose", text }] });
const HELPER = [
  say(1, "human", "look for the kettle"),
  say(2, "assistant", "I found it: the Amber Kettle stands behind the door."),
  say(3, "assistant", "Nothing else is there."),
];

/** A page with results: one line each, with the link every such page makes. */
function Results({ sid, line, entry }: { sid: string; line: Line; entry: boolean }) {
  const at = useLocation();
  const key = resultsEntry(at.state) ?? at.key;
  const door = useFoundDoor(WORDS, entry ? key : undefined);
  return (
    <>
      <output data-testid="results">{at.pathname + at.search}</output>
      <output data-testid="entry">{key}</output>
      <Link {...door(foundLineUrl(sid, line), { line: line.text, helper: line.helper })}>the line</Link>
    </>
  );
}

/** The reader, as far as this goes: which page at which turn, its strip, and the arrow back of its bar. */
function Reader() {
  const at = useLocation();
  const navigate = useNavigate();
  const sid = at.pathname.split("/").pop()!.replace(".html", "");
  const back = returnTarget("demo", `art-${sid}`, wayBack(at.state));
  return (
    <>
      <output data-testid="reader">{at.pathname + at.search}</output>
      <SessionContextCard session={talks[sid] as unknown as SessionRow} newest onJumpToOutcome={() => {}} />
      <button type="button" onClick={() => navigate(back.to, { state: back.state })}>
        {back.label}
      </button>
      {/* What the reader does when a panel opens: a new address, without what the link said. */}
      <button type="button" onClick={() => navigate(`${at.pathname}${at.search}&panel=notes`, { replace: true })}>
        open a panel
      </button>
    </>
  );
}

type Line = LinePlace & { text: string; helper?: string };

function show(sid: string, line: Line, from = SEARCH, entry = false) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[from]}>
        <Routes>
          <Route path="/search" element={<Results sid={sid} line={line} entry={entry} />} />
          <Route path="/sessions" element={<Results sid={sid} line={line} entry={entry} />} />
          <Route path="/sessions/:sid" element={<SessionPage />} />
          <Route path="/a/:kb/*" element={<Reader />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}
const follow = () => fireEvent.click(screen.getByRole("link", { name: "the line" }));
const marks = (el: HTMLElement) => [...el.querySelectorAll("mark")].map((x) => x.textContent);
const line = (over: Partial<Line> = {}): Line => ({ turn: TURN, text: "the Amber Kettle stands", ...over });
const ofHelper = line({ helper_agent: "a1", helper: "find the kettle" });

beforeEach(() => {
  m.phone = false;
  sessionStorage.clear();
  forgetSaid();
  forgetLastViews();
  talks = { s1: talk("s1") };
  daemon = makeDaemon({ "s1?agent=a1": { turns: HELPER } }, { s1: "g1" });
  const view = stubDaemon(daemon);
  vi.stubGlobal("fetch", async (input: unknown) => {
    const { pathname } = new URL(String(input), "http://x");
    const ok = (body: unknown) => ({ ok: true, status: 200, statusText: "OK", json: async () => body });
    const one = /^\/api\/sessions\/([^/]+)(\/card|\/children)?$/.exec(pathname);
    const known = one ? talks[one[1]] : undefined;
    if (one && known !== undefined) {
      if (one[2] === "/card") return ok(cardOf(one[1]));
      if (one[2] === undefined && known !== null) return ok(known);
    }
    return view(String(input));
  });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("a line of the conversation itself", () => {
  it("opens the transcript at that message, and the arrow leads back to the same search", async () => {
    show("s1", line());
    follow();
    expect((await screen.findByTestId("reader")).textContent).toBe(`/a/demo/s1.html?turn=${TURN}`);
    // Also after the reader changed its own address, which drops what the link said.
    fireEvent.click(screen.getByRole("button", { name: "open a panel" }));
    fireEvent.click(screen.getByRole("button", { name: "Back to search results" }));
    expect(screen.getByTestId("results").textContent).toBe(SEARCH);
  });

  it("the Worklog is named with the entry its answer is kept by", async () => {
    show("s1", line(), "/sessions?days=1", true);
    const entry = screen.getByTestId("entry").textContent;
    follow();
    await screen.findByTestId("reader");
    fireEvent.click(screen.getByRole("button", { name: "Back to search results" }));
    expect(screen.getByTestId("results").textContent).toBe("/sessions?days=1");
    expect(screen.getByTestId("entry").textContent).toBe(entry);
  });

  it("a later part of a long conversation opens on the page of that part", async () => {
    talks["s1-p02"] = talk("s1-p02");
    show("s1", line({ part: "s1-p02" }));
    follow();
    expect((await screen.findByTestId("reader")).textContent).toBe(`/a/demo/s1-p02.html?turn=${TURN}`);
  });

  it("says so when the transcript cannot be read, and the arrow of that page leads to the search too", async () => {
    talks.s1 = null;
    show("s1", line());
    follow();
    expect(await screen.findByTestId("session-turn-missing")).toBeTruthy();
    fireEvent.click(screen.getByTestId("session-back"));
    expect(screen.getByTestId("results").textContent).toBe(SEARCH);
  });
});

describe("a line of an omp helper", () => {
  it("opens the helper's own page, which names the conversation it worked for", async () => {
    talks.kid = talk("kid", { harness: "omp", root_session_id: "s1" });
    show("s1", line({ helper_session: "kid", helper: "find the kettle" }));
    follow();
    expect((await screen.findByTestId("reader")).textContent).toBe(`/a/demo/kid.html?turn=${TURN}`);
    const parent = await screen.findByRole("link", { name: "talk s1" });
    expect(parent.getAttribute("href")).toBe("/sessions/s1");
    expect(screen.getByTestId("session-context-of").textContent).toBe("helper of talk s1");
    fireEvent.click(screen.getByRole("button", { name: "Back to search results" }));
    expect(screen.getByTestId("results").textContent).toBe(SEARCH);
  });
});

describe("a line of a run that an agent started", () => {
  it("names the conversation of that agent, and does not call the run its helper", async () => {
    talks.run = talk("run", { parent_session_id: "s1" });
    show("run", line());
    follow();
    await screen.findByRole("link", { name: "talk s1" });
    expect(screen.getByTestId("session-context-of").textContent).toBe("started by the agent of talk s1");
  });
});

describe("a line of a Claude Code helper", () => {
  it("shows the message on top of the conversation's page: who said it, the words marked, a little around it", async () => {
    show("s1", ofHelper);
    follow();
    const card = await screen.findByTestId("helper-said");
    const text = await within(card).findByTestId("helper-said-text");
    expect(within(card).getByRole("heading").textContent).toBe("Said by helper find the kettle");
    expect(text.textContent).toBe("I found it: the Amber Kettle stands behind the door.");
    expect(marks(text)).toEqual(["Amber Kettle"]);
    expect(within(card).getAllByTestId("helper-said-beside").map((x) => x.textContent)).toEqual([
      "Asked: look for the kettle",
      "Helper: Nothing else is there.",
    ]);
    // On this page: it is in no transcript.
    expect(screen.queryByTestId("reader")).toBeNull();
    fireEvent.click(screen.getByTestId("session-back"));
    expect(screen.getByTestId("results").textContent).toBe(SEARCH);
  });

  it("on a phone is the message alone, with one button for the rest", async () => {
    m.phone = true;
    show("s1", ofHelper);
    follow();
    expect(marks(await screen.findByTestId("helper-said-text"))).toEqual(["Amber Kettle"]);
    expect(screen.queryByTestId("helper-said-beside")).toBeNull();
    fireEvent.click(screen.getByTestId("helper-said-around"));
    expect(screen.getAllByTestId("helper-said-beside")).toHaveLength(2);
    expect(screen.queryByTestId("helper-said-around")).toBeNull();
  });

  it("shows the part of a long message the words are in, and the whole of it on request", async () => {
    const long = `${"before ".repeat(200)}the amber kettle ${"after ".repeat(200)}end`;
    daemon.transcripts["s1?agent=a1"] = { turns: [say(2, "assistant", long)] };
    show("s1", ofHelper);
    follow();
    const text = await screen.findByTestId("helper-said-text");
    expect(marks(text)).toEqual(["amber kettle"]);
    expect(text.textContent!.length).toBeLessThan(800);
    fireEvent.click(screen.getByTestId("helper-said-whole"));
    expect(screen.getByTestId("helper-said-text").textContent).toBe(long);
    expect(screen.queryByTestId("helper-said-whole")).toBeNull();
  });

  it("opened by its address shows the same message, without a name and without marks", async () => {
    show("s1", ofHelper, foundLineUrl("s1", ofHelper));
    const text = await screen.findByTestId("helper-said-text");
    expect(text.textContent).toContain("Amber Kettle");
    expect(marks(text)).toEqual([]);
    expect(within(screen.getByTestId("helper-said")).getByRole("heading").textContent).toBe("Said by a helper");
    // Nobody named a page before this one: the arrow leads to the Worklog.
    expect(screen.getByTestId("session-back").getAttribute("href")).toBe("/sessions");
  });

  it("keeps the line of the result, and says why, when the message is not there", async () => {
    daemon.transcripts["s1?agent=a1"] = { turns: [], available: false };
    show("s1", ofHelper);
    follow();
    expect((await screen.findByTestId("helper-said-note")).textContent).toBe("What this helper said was not saved.");
    expect(screen.getByTestId("helper-said-text").textContent).toBe("the Amber Kettle stands");
    cleanup();
    daemon.transcripts["s1?agent=a1"] = { turns: [HELPER[0]], truncated: true };
    show("s1", ofHelper);
    follow();
    expect((await screen.findByTestId("helper-said-note")).textContent).toBe("This message was cut when the conversation was saved.");
    cleanup();
    delete daemon.transcripts["s1?agent=a1"];
    show("s1", ofHelper);
    follow();
    expect((await screen.findByTestId("helper-said-note")).textContent).toBe("This helper is not in the saved conversation.");
  });

  it("a read that failed says so and can be tried again", async () => {
    daemon.transcripts["s1?agent=a1"] = { turns: HELPER, status: 500 };
    show("s1", ofHelper);
    follow();
    const note = await screen.findByRole("alert");
    expect(note.textContent).toContain("could not be read");
    daemon.transcripts["s1?agent=a1"] = { turns: HELPER };
    fireEvent.click(within(note).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(marks(screen.getByTestId("helper-said-text"))).toEqual(["Amber Kettle"]));
  });
});
