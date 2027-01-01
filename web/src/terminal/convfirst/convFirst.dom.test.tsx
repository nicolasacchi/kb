// @vitest-environment jsdom
//
// "Open agents as: Conversation", through the real terminal page, view, composer, answers and pool. The terminal's
// panel is a stand-in that does what makes a terminal cost something: it takes an engine from the pool and, for a
// new one, asks for a ticket and opens a socket. The daemon is a stub; what it holds is invented.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { TermRow } from "../../api/terms";

vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  useIdentity: () => ({ terminal_admitted: true }) as never,
}));
vi.mock("../../components/ConfirmProvider", () => ({ useConfirm: () => async () => true, useConfirmOptional: () => async () => true }));
vi.mock("../prefetchPanel", () => ({ prefetchTerminalPanel: vi.fn() }));
vi.mock("../switcher/TermSwitcher", () => ({ __esModule: true, default: () => null }));
vi.mock("../commands/palette/CommandsButton", () => ({ CommandsButton: () => null }));
vi.mock("../TerminalPanel.lazy", async () => {
  const { useLayoutEffect } = await import("react");
  const { acquireEngine, releaseEngine } = await import("../enginePool");
  const { fakeEngine } = await import("../enginePool.testkit");
  const { mintOrTake } = await import("../ticketStash");
  return {
    __esModule: true,
    default: function Terminal(p: { termId: string; conversation?: { show: () => void; first: boolean } }) {
      useLayoutEffect(() => {
        const { token, reused } = acquireEngine(p.termId, "desktop", () => fakeEngine(p.termId));
        if (!reused) {
          void mintOrTake(p.termId);
          new WebSocket(`ws://kb.test/api/terms/${p.termId}/ws`);
        }
        return () => releaseEngine(p.termId, token);
      }, [p.termId]);
      return (
        <div data-testid="terminal" data-first={String(p.conversation?.first ?? "none")}>
          <button type="button" data-testid="to-conversation" onClick={() => p.conversation?.show()}>
            Conversation
          </button>
        </div>
      );
    },
  };
});

import TermPageRoute from "../../routes/termPage";
import { resetConvTailBackoff } from "../../hooks/useConvTail";
import { __resetAnswered } from "../../lib/answeredHere";
import { toast } from "../../lib/toast";
import { answered, INPUT_BOX, kindOf } from "../attach/attach.testkit";
import { attachFiles } from "../attach/attach";
import { fetchTransport } from "../files/filesApi";
import { resetRecent } from "../files/recentStore";
import { resetUploads, setUploadTransport } from "../files/uploadRunner";
import { clearConvPlaces } from "../convview/ConvView";
import { makeServer, mkTurn, stubView, type FakeServer } from "../convview/convTurnsFixture.testutil";
import { clearPool, openTerminals } from "../enginePool";
import { __resetPageFullscreen, togglePageFullscreen } from "../pageFullscreen";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { resetStillAskingForTests } from "../needs/stillAsking";
import { getOpenAs, resetOpenAsForTest, setOpenAs } from "../openAs";
import { CAPTION } from "../phone/planSend";
import { SETTLE_MS } from "../pressGuards";
import { fakeDt } from "../upload.testkit";
import { __resetTicketStash } from "../ticketStash";
import { resetHideBarForTest } from "../barHide";
import { ASK_MS, NOTHING_TO_SHOW } from "./useOpenView";

const SID = "sid-1";
const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

const wire = {
  srv: null as unknown as FakeServer,
  term: null as unknown as TermRow,
  live: [] as LiveStatusRow[],
  /** Every POST, by its last path segment. */
  posts: [] as Array<{ op: string; body: Record<string, unknown> | null }>,
  sockets: 0,
  tail: { schema: "kb-conv-tail/1", available: false, reason: "tail-unavailable" } as Record<string, unknown>,
  prompt: null as null | { lines: string[]; token: string },
  /** The screen while it shows no question. */
  screen: "",
  /** Holds the answer to the conversation read. */
  gate: Promise.resolve() as Promise<void>,
  /** Null: a daemon from before the named groups. */
  groups: null as null | unknown[],
};

const media = (phone: boolean): void =>
  void vi.stubGlobal("matchMedia", (q: string) => ({ matches: phone && !q.includes("reduced-motion"), media: q, addEventListener() {}, removeEventListener() {} }) as unknown as MediaQueryList);

beforeAll(async () => {
  // Both chunks take a while to load; under the fake clock nothing would wait for them.
  await import("../TerminalPanel.lazy");
  await import("./ConvPanel");
}, 60_000);

beforeEach(() => {
  vi.useFakeTimers();
  setUploadTransport(fetchTransport);
  localStorage.clear();
  resetHideBarForTest();
  resetOpenAsForTest();
  __resetTicketStash();
  clearConvPlaces();
  resetConvTailBackoff();
  media(false);
  wire.srv = makeServer(
    Array.from({ length: 4 }, (_, i) => mkTurn(i, { role: i % 2 === 0 ? "human" : "assistant", items: [{ item: "Prose", text: `synthetic turn ${i}` }] })),
  );
  Object.assign(wire, {
    term: mkTerm("t1", { harness: "omp", cwd: "/w/alpha", session_id: SID }),
    live: [mkLive(SID, { harness: "omp", term: "t1" })],
    posts: [],
    sockets: 0,
    tail: { schema: "kb-conv-tail/1", available: false, reason: "tail-unavailable" },
    prompt: null,
    screen: "",
    gate: Promise.resolve(),
    groups: null,
  });
  const view = stubView(wire.srv);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
      const { pathname } = new URL(String(input), "http://kb.test");
      if (init?.method === "POST") {
        wire.posts.push({ op: pathname.split("/").pop()!, body: typeof init.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : null });
        if (pathname.endsWith("/files")) {
          const name = new URL(String(input), "http://kb.test").searchParams.get("name")!;
          return json(answered(name, kindOf(name)));
        }
        return json(pathname.endsWith("/ticket") ? { ticket: `ticket-${wire.posts.length}`, expires_in: 30, term: "t1" } : {});
      }
      if (pathname === "/api/terms") return json({ terms: [wire.term] });
      if (pathname === "/api/groups" && wire.groups !== null) return json({ rev: 1, groups: wire.groups });
      if (pathname === "/api/sessions/live-status") return json({ sessions: wire.live });
      if (pathname.endsWith("/conversation/tail")) return json(wire.tail);
      if (pathname.endsWith("/read")) {
        // As the daemon: a read that finds the input box closes the question.
        if (wire.prompt === null && wire.screen !== "") wire.live = wire.live.map((r) => ({ ...r, blocked: false }));
        return json({ text: wire.prompt?.lines.join("\n") ?? wire.screen, truncated: false, prompt: wire.prompt });
      }
      if (pathname.endsWith("/view")) {
        await wire.gate;
        return view(input) as unknown as Promise<Response>;
      }
      return json({}, 404);
    }),
  );
  vi.stubGlobal(
    "WebSocket",
    class {
      constructor() {
        wire.sockets += 1;
      }
    },
  );
  vi.spyOn(toast, "info");
});
afterEach(() => {
  cleanup();
  __resetPageFullscreen();
  clearPool();
  resetUploads();
  resetRecent();
  resetStillAskingForTests();
  __resetAnswered();
  setUploadTransport(undefined);
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

async function pass(ms = 20): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}
/** Every answer that is due, and what follows from it. */
async function settle(): Promise<void> {
  for (let i = 0; i < 10; i += 1) await pass();
}
async function open(path = "/terminals/t1"): Promise<void> {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[path]}>
        <Routes>
          <Route path="/terminals/:id" element={<TermPageRoute />} />
          <Route path="*" element={null} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  await settle();
}

const conversation = (): HTMLElement | null => screen.queryByTestId("convview");
const terminal = (): HTMLElement | null => screen.queryByTestId("terminal");
const composer = (): HTMLTextAreaElement => screen.getByTestId("kb-drive-input") as HTMLTextAreaElement;
const sent = (op: string): Array<Record<string, unknown> | null> => wire.posts.filter((p) => p.op === op).map((p) => p.body);
async function say(text: string): Promise<void> {
  fireEvent.change(composer(), { target: { value: text } });
  fireEvent.keyDown(composer(), { key: "Enter" });
  await settle();
}
/** Nothing of a terminal exists. */
function nothingConnected(): void {
  expect(terminal()).toBeNull();
  expect(sent("ticket")).toEqual([]);
  expect(wire.sockets).toBe(0);
  expect(openTerminals()).toEqual([]);
}

describe("agents open as conversations", () => {
  beforeEach(() => setOpenAs("conversation"));

  it.each(["claude", "omp"])("Quote on an answer of %s goes into the message, behind what is written, and nothing is sent", async (harness) => {
    Object.assign(wire.term, { harness, bracket_paste_flag: true });
    await open();
    fireEvent.change(composer(), { target: { value: "about this:" } });
    fireEvent.click(screen.getAllByTestId("convview-quote-answer").at(-1)!);
    await settle();
    expect(composer().value).toBe('about this:\n"synthetic turn 3" ');
    expect(document.activeElement).toBe(composer());
    expect(sent("paste")).toEqual([]);
    nothingConnected();
  });

  it.each([false, true])("a bound omp terminal shows its conversation: no engine, no ticket, no socket (phone: %s)", async (phone) => {
    media(phone);
    await open();
    expect(conversation()!.textContent).toContain("synthetic turn 3");
    expect(conversation()!.hasAttribute("data-phone")).toBe(phone);
    expect(composer()).toBeTruthy();
    // There is no terminal under it to close it for.
    expect(screen.queryByTestId("convview-close")).toBeNull();
    nothingConnected();
  });

  it("while it is not known whether there is one, the page loads: never the terminal, never an empty conversation", async () => {
    let answer = (): void => undefined;
    wire.gate = new Promise((r) => (answer = r));
    await open();
    expect(screen.getByText("Loading terminal")).toBeTruthy();
    expect(conversation()).toBeNull();
    nothingConnected();
    answer();
    await settle();
    expect(conversation()).not.toBeNull();
    nothingConnected();
  });

  it.each<[string, () => void]>([
    ["a shell", () => Object.assign(wire.term, { harness: "shell", session_id: null })],
    ["a harness without a view", () => Object.assign(wire.term, { harness: "codex" })],
    ["a terminal with no session", () => Object.assign(wire.term, { session_id: null })],
    ["a session that is only guessed from the folder", () => Object.assign(wire.term, { session_id: null, session_hint: { session_id: SID, via: "cwd" } })],
    ["a full-screen Claude", () => Object.assign(wire.term, { harness: "claude", renderer: "fullscreen" })],
    ["one that ended without a session", () => Object.assign(wire.term, { session_id: null, pane_dead: true, exit_code: 0 })],
    ["a conversation that cannot be read", () => void (wire.srv.status = 500)],
    ["a session with nothing to show", () => void (wire.srv.turns = [])],
  ])("%s opens its terminal, once", async (_what, given) => {
    given();
    await open();
    expect(terminal()).not.toBeNull();
    expect(conversation()).toBeNull();
    expect(sent("ticket")).toHaveLength(1);
    expect(wire.sockets).toBe(1);
  });

  it("a conversation that does not answer is not waited for longer than ASK_MS", async () => {
    wire.gate = new Promise(() => undefined);
    await open();
    expect(terminal()).toBeNull();
    await pass(ASK_MS);
    await settle();
    expect(terminal()).not.toBeNull();
  });

  it("the first turn, which no capture has, is shown from the live tail", async () => {
    wire.srv.turns = [];
    wire.live = [mkLive(SID, { harness: "omp", term: "t1", state: "working" })];
    wire.tail = {
      schema: "kb-conv-tail/1",
      available: true,
      session_id: SID,
      turns: [{ ...mkTurn(0, { items: [{ item: "Prose", text: "the very first prompt" }] }), provisional: false, stable: true }],
      capture_newest_turn_id: null,
      next_from: 0,
      size: 1,
      gap: false,
      as_of_unix: Math.floor(Date.now() / 1000),
    };
    await open();
    expect(conversation()!.textContent).toContain("the very first prompt");
    nothingConnected();
  });

  it.each([
    ["working", true],
    ["waiting", false],
  ])("a session with no transcript yet shows its conversation only while its first answer is written (%s)", async (state, shown) => {
    wire.srv.turns = [];
    wire.live = [mkLive(SID, { harness: "omp", term: "t1", state: state as LiveStatusRow["state"] })];
    wire.tail = { schema: "kb-conv-tail/1", available: false, reason: "not-found", session_id: SID };
    await open();
    expect(conversation() !== null).toBe(shown);
    expect(sent("ticket")).toHaveLength(shown ? 0 : 1);
  });

  it("Show terminal connects it once; back and forth keeps the terminal open and the message being written", async () => {
    await open();
    fireEvent.change(composer(), { target: { value: "half a thought" } });
    fireEvent.click(screen.getByTestId("convpanel-show-terminal"));
    await settle();
    expect(conversation()).toBeNull();
    expect(sent("ticket")).toHaveLength(1);
    expect(terminal()!.dataset.first).toBe("true");

    fireEvent.click(screen.getByTestId("to-conversation"));
    await settle();
    expect(terminal()).toBeNull();
    expect(composer().value).toBe("half a thought");
    expect(openTerminals()).toEqual([{ id: "t1", shown: false, asleep: false }]);

    fireEvent.click(screen.getByTestId("kb-term-bar-conversation"));
    await settle();
    expect(terminal()).not.toBeNull();
    expect(sent("ticket")).toHaveLength(1);
    expect(wire.sockets).toBe(1);
    // One terminal was opened the other way: the setting is what it was.
    expect(getOpenAs()).toBe("conversation");
  });

  it("full screen is kept from the conversation to its terminal and back; the composer has the key that ends it", async () => {
    const cover = (): string | undefined => document.querySelector<HTMLElement>("[data-kb-cover]")?.dataset.kbPane;
    await open();
    await act(async () => screen.getByTestId("kb-term-fullscreen").click());
    expect(cover()).toBe("t1");
    expect(screen.getByTestId("kb-terminal").hasAttribute("data-kb-term-fullscreen")).toBe(true);
    // The frame is the cover; the panel in it is not one of its own.
    expect(screen.getByTestId("kb-terminal").hasAttribute("data-kb-cover")).toBe(false);
    const frame = document.querySelector("[data-kb-cover]");
    fireEvent.click(screen.getByTestId("convpanel-show-terminal"));
    await settle();
    expect(terminal()).not.toBeNull();
    expect(cover()).toBe("t1");
    fireEvent.click(screen.getByTestId("to-conversation"));
    await settle();
    expect(conversation()).not.toBeNull();
    expect(document.querySelector("[data-kb-cover]")).toBe(frame);
    // The conversation in the terminal's place has the same slim bar, the same rows, and one way out.
    expect(screen.getByTestId("kb-term-bar").hasAttribute("data-slim")).toBe(true);
    expect(screen.getAllByRole("button", { name: "Exit full screen" })).toHaveLength(1);
    expect(screen.queryByTestId("kb-term-close")).toBeNull();
    fireEvent.click(screen.getByTestId("kb-term-more"));
    expect(screen.getByTestId("kb-term-more-close")).toBeTruthy();
    expect(screen.getByTestId("kb-term-bar").hasAttribute("data-hide")).toBe(false);
    fireEvent.click(screen.getByTestId("kb-term-more-hide-bar"));
    expect(screen.getByTestId("kb-term-bar").hasAttribute("data-hide")).toBe(true);
    fireEvent.keyDown(composer(), { key: "F11", shiftKey: true });
    await settle();
    expect(cover()).toBeUndefined();
    expect(screen.getByTestId("kb-term-bar").hasAttribute("data-hide")).toBe(false);
    expect(screen.getByTestId("kb-term-fullscreen").getAttribute("aria-label")).toBe("Full screen");
  });

  it("More moves the open terminal to a group, where the daemon has groups", async () => {
    await open();
    fireEvent.click(screen.getByTestId("kb-term-more"));
    expect(screen.queryByTestId("kb-term-more-move-group")).toBeNull();
    cleanup();
    wire.groups = [{ id: "g1", name: "Corpora", created_unix: 1, used_unix: 1, kept: false, heading: true }];
    await open();
    fireEvent.click(screen.getByTestId("kb-term-more"));
    fireEvent.click(screen.getByTestId("kb-term-more-move-group"));
    await settle();
    fireEvent.click(screen.getByTestId("group-choice"));
    await settle();
    expect(wire.posts.filter((p) => p.op === "place").map((p) => p.body)).toEqual([{ term: "t1", group: "g1" }]);
  });

  it("an open Change model dialog is the same one when full screen begins and ends under it", async () => {
    await open();
    fireEvent.click(screen.getByTestId("kb-term-more"));
    fireEvent.click(screen.getByTestId("kb-term-more-model"));
    await settle();
    const dialog = screen.getByTestId("model-dialog");
    fireEvent.change(screen.getByTestId("model-other"), { target: { value: "half a na" } });
    for (const on of [true, false]) {
      await act(async () => togglePageFullscreen(false));
      expect(document.querySelector("[data-kb-cover]") !== null).toBe(on);
      expect(screen.getByTestId("model-dialog")).toBe(dialog);
      expect(dialog.isConnected && dialog.closest("[inert]") === null).toBe(true);
      expect((screen.getByTestId("model-other") as HTMLInputElement).value).toBe("half a na");
    }
  });

  it("Show terminal asks for the ticket at once, before the terminal's panel is there; its connection spends that one", async () => {
    await open();
    nothingConnected();
    await act(async () => {
      screen.getByTestId("convpanel-show-terminal").click();
      // Still inside the press: nothing was drawn for it yet.
      expect(terminal()).toBeNull();
      expect(sent("ticket")).toHaveLength(1);
    });
    await settle();
    expect(terminal()).not.toBeNull();
    expect(sent("ticket")).toHaveLength(1);
    expect(wire.sockets).toBe(1);
  });

  it("a message goes in one request, and a command that opens no menu is run by its own Enter", async () => {
    await open();
    await say("fix the test");
    expect(sent("paste")).toEqual([{ text: "fix the test", enter: true }]);
    expect(composer().value).toBe("");
    await say("/compact keep the plan");
    expect(sent("paste")[1]).toEqual({ text: "/compact keep the plan" });
    expect(sent("keys")).toEqual([{ keys: ["Enter"] }]);
    nothingConnected();
  });

  it("a command that may open a menu opens the terminal, says so, and is not entered", async () => {
    await open();
    await say("/model");
    expect(terminal()).not.toBeNull();
    expect(sent("paste")).toEqual([{ text: "/model" }]);
    expect(sent("keys")).toEqual([]);
    expect(vi.mocked(toast.info).mock.calls[0][0]).toContain("/model may open a menu");
    // It was sent: it does not wait in the composer for the way back.
    fireEvent.click(screen.getByTestId("to-conversation"));
    await settle();
    expect(composer().value).toBe("");
  });

  it("a question is answered in place, bound to the prompt on the screen, without a terminal", async () => {
    wire.live = [
      mkLive(SID, { harness: "claude", term: "t1", blocked: true, blocked_since_unix: 100, state: "working", request: { kind: "permission", tool: "Bash", summary: "cargo test" } }),
    ];
    wire.term = mkTerm("t1", { harness: "claude", session_id: SID, blocked: true });
    wire.prompt = { lines: [" Do you want to proceed?", " \u276f 1. Yes", "   2. No"], token: "tok-1" };
    await open();
    await pass(SETTLE_MS);
    expect(screen.getByTestId("answer-screen").textContent).toContain("Do you want to proceed?");
    // Text would go into the question: it is kept until that is answered.
    await say("and then the lint");
    expect(sent("paste")).toEqual([]);
    expect(composer().value).toBe("and then the lint");
    expect(screen.getByTestId("kb-drive-caption").textContent).toBe(CAPTION.answerFirst);

    fireEvent.click(screen.getByTestId("answer-1"));
    await settle();
    expect(sent("keys")).toEqual([{ keys: ["1"], prompt: "tok-1" }]);
    nothingConnected();
  });

  it("an agent open larger lies over the conversation, not over the composer; F6 and closing go to the composer", async () => {
    await open("/terminals/t1?agent=t1//a1");
    const view = screen.getByTestId("agent-large");
    expect(document.activeElement).toBe(view);
    expect(view.previousElementSibling!.getAttribute("data-testid")).toBe("convpanel-view");
    expect(view.previousElementSibling!.hasAttribute("inert")).toBe(true);
    expect(composer().closest("[inert]")).toBeNull();
    fireEvent.keyDown(view, { key: "F6" });
    expect(document.activeElement).toBe(composer());
    view.focus();
    fireEvent.keyDown(view, { key: "Escape" });
    await settle();
    expect(screen.queryByTestId("agent-large")).toBeNull();
    expect(conversation()!.closest("[inert]")).toBeNull();
    expect(document.activeElement).toBe(composer());
    nothingConnected();
  });

  it("a picture and a text file dropped on it are uploaded and written on the prompt, without Enter", async () => {
    await open();
    const files = [new File([new Uint8Array(4)], "p.png", { type: "image/png" }), new File(["hi"], "n.txt", { type: "text/plain" })];
    const dataTransfer = fakeDt({ types: ["Files"], files });
    // False: the browser's own action is off.
    expect(fireEvent.dragOver(screen.getByTestId("kb-terminal"), { dataTransfer })).toBe(false);
    expect(screen.getByTestId("kb-attach-drop")).toBeTruthy();
    expect(fireEvent.drop(screen.getByTestId("convpanel-view"), { dataTransfer })).toBe(false);
    expect(screen.queryByTestId("kb-attach-drop")).toBeNull();
    // At the drop: what is typed next is the message to these files, not input of another pane.
    expect(document.activeElement).toBe(composer());
    await settle();
    expect(sent("files")).toHaveLength(2);
    // For omp a picture goes in a paste of its own.
    expect(sent("paste").map((b) => b?.text)).toEqual(["/up/p.png ", "@/up/n.txt "]);
    expect(sent("keys")).toEqual([]);
    expect(screen.getByTestId("kb-drive-chip").textContent).toBe("2 files");
    expect(fireEvent.dragOver(screen.getByTestId("kb-terminal"), { dataTransfer: fakeDt({ types: ["text/plain"] }) })).toBe(true);
  });

  it("More, Upload files opens the files, and what is chosen is on the prompt for the next message", async () => {
    await open();
    fireEvent.click(screen.getByTestId("kb-term-more"));
    const input = screen.getByTestId("kb-term-file") as HTMLInputElement;
    const opened = vi.spyOn(input, "click");
    fireEvent.click(screen.getByTestId("kb-term-more-attach"));
    expect(opened).toHaveBeenCalledTimes(1);
    fireEvent.change(input, { target: { files: [new File(["hi"], "n.txt", { type: "text/plain" })] } });
    await settle();
    expect(sent("paste").map((b) => b?.text)).toEqual(["@/up/n.txt "]);
    expect(screen.getByTestId("kb-drive-chip").textContent).toBe("n.txt");
    await say("read it");
    expect(sent("paste").map((b) => b?.text)).toEqual(["@/up/n.txt ", "read it"]);
    expect(screen.queryByTestId("kb-drive-chip")).toBeNull();
  });

  it("while the agent asks, a file that arrives from elsewhere is not written into the question", async () => {
    wire.live = [
      mkLive(SID, { harness: "claude", term: "t1", blocked: true, blocked_since_unix: 100, state: "working", request: { kind: "permission", tool: "Bash", summary: "cargo test" } }),
    ];
    wire.term = mkTerm("t1", { harness: "claude", session_id: SID, blocked: true });
    wire.prompt = { lines: [" Do you want to proceed?", " \u276f 1. Yes", "   2. No"], token: "tok-1" };
    await open();
    const err = vi.spyOn(toast, "err");
    await act(async () => void attachFiles("t1", [new File(["hi"], "n.txt", { type: "text/plain" })], { harness: "claude" }));
    await settle();
    expect(sent("files")).toHaveLength(1);
    expect(sent("paste")).toEqual([]);
    expect(err).toHaveBeenCalledWith("Uploaded. The agent waits for your answer.", expect.objectContaining({ label: "Try again" }));
  });

  describe("a question whose answer the live row has not heard of", () => {
    /** Claude: approved in the terminal, and its tool runs. The row says blocked, the screen has the input box. */
    const old = (over: Partial<LiveStatusRow> = {}): void => {
      wire.live = [
        mkLive(SID, { harness: "claude", term: "t1", blocked: true, blocked_since_unix: 100, state: "working", request: { kind: "permission", tool: "Bash", summary: "cargo test" }, ...over }),
      ];
      wire.term = mkTerm("t1", { harness: "claude", session_id: SID, blocked: true });
      wire.screen = INPUT_BOX.text;
    };

    it("a message goes, with its Enter", async () => {
      old();
      await open();
      await say("and then the lint");
      expect(sent("paste")).toEqual([expect.objectContaining({ text: "and then the lint", enter: true })]);
      expect(composer().value).toBe("");
    });

    it("two presses of Enter send it once", async () => {
      old();
      await open();
      fireEvent.change(composer(), { target: { value: "once" } });
      fireEvent.keyDown(composer(), { key: "Enter" });
      fireEvent.keyDown(composer(), { key: "Enter" });
      await settle();
      expect(sent("paste")).toHaveLength(1);
    });

    it("a file dropped on it is written on the prompt", async () => {
      old();
      await open();
      const dataTransfer = fakeDt({ types: ["Files"], files: [new File(["hi"], "n.txt", { type: "text/plain" })] });
      fireEvent.drop(screen.getByTestId("convpanel-view"), { dataTransfer });
      await settle();
      expect(sent("paste").map((b) => b?.text)).toEqual(["@/up/n.txt "]);
    });

    it("Stop stops the tool; on an open question it sends no Esc, which would refuse it", async () => {
      old();
      await open();
      fireEvent.click(screen.getByTestId("convpanel-stop"));
      await settle();
      expect(sent("keys")).toEqual([{ keys: ["Esc"] }]);
      cleanup();
      resetStillAskingForTests();
      wire.posts = [];
      old({ blocked_since_unix: 101 });
      wire.prompt = { lines: [" Do you want to proceed?", " \u276f 1. Yes", "   2. No"], token: "tok-1" };
      await open();
      const stop = screen.getByTestId("convpanel-stop");
      expect([stop.getAttribute("aria-disabled"), stop.getAttribute("title")]).toEqual(["true", "The agent waits for your answer"]);
      fireEvent.click(stop);
      await settle();
      expect(sent("keys")).toEqual([]);
    });

    it("while kb is not sure, Stop works and gives no reason that may be false; the page says it is not sure", async () => {
      old({ asks_unsure: true } as Partial<LiveStatusRow>);
      // Nothing on the screen that says either way.
      wire.screen = "";
      await open();
      const stop = screen.getByTestId("convpanel-stop");
      expect([stop.getAttribute("aria-disabled"), stop.getAttribute("title")]).toEqual(["false", "Stop the agent"]);
      expect(screen.getByTestId("convview-footer").textContent).toContain("May still be waiting for you");
      fireEvent.click(stop);
      await settle();
      expect(sent("keys")).toEqual([{ keys: ["Esc"] }]);
    });
  });

  it("the Stop button names no key", async () => {
    wire.live = [mkLive(SID, { harness: "omp", term: "t1", state: "working" })];
    await open();
    expect(screen.getByTestId("convpanel-stop").getAttribute("title")).toBe("Stop the agent");
  });

  it("Stop is one Esc while the agent works, and nothing while it does not", async () => {
    await open();
    fireEvent.click(screen.getByTestId("convpanel-stop"));
    await settle();
    expect(sent("keys")).toEqual([]);
    cleanup();
    wire.live = [mkLive(SID, { harness: "omp", term: "t1", state: "working" })];
    await open();
    fireEvent.click(screen.getByTestId("convpanel-stop"));
    fireEvent.click(screen.getByTestId("convpanel-stop"));
    await settle();
    expect(sent("keys")).toEqual([{ keys: ["Esc"] }]);
  });

  it("the state is the list's and the live status's; what neither knows is not shown", async () => {
    wire.live = [mkLive(SID, { harness: "omp", term: "t1", state: "working" })];
    await open();
    expect(screen.getByTestId("kb-term-state").textContent).toBe("working");
    expect(screen.queryByTestId("kb-term-overlay")).toBeNull();
    cleanup();

    wire.term = { ...wire.term, stale: true };
    wire.live = [];
    await open();
    expect(screen.queryByTestId("kb-term-state")).toBeNull();
    expect(screen.getByTestId("convpanel-over").textContent).toContain("does not answer now");
    cleanup();

    wire.term = { ...wire.term, stale: false, pane_dead: true, exit_code: 3 };
    await open();
    expect(screen.getByTestId("kb-term-state").textContent).toBe("ended");
    expect(screen.getByTestId("convpanel-over").textContent).toContain("exited with code 3");
    expect(screen.queryByTestId("kb-drive-input")).toBeNull();
    nothingConnected();
  });
});

describe("agents open as terminals (the default)", () => {
  it("opens the terminal at once and asks for no turns", async () => {
    await open();
    expect(terminal()!.dataset.first).toBe("false");
    expect(conversation()).toBeNull();
    expect(sent("ticket")).toHaveLength(1);
    // The mark on the Files tab reads the end of the conversation; the turns to be read are asked for with their own query.
    expect(wire.srv.calls.filter((c) => /fields=turns/.test(c) && !c.endsWith("turns=60"))).toEqual([]);
  });

  it("one terminal can be shown as its conversation, and the setting stays", async () => {
    await open();
    fireEvent.click(screen.getByTestId("to-conversation"));
    await settle();
    expect(conversation()).not.toBeNull();
    expect(getOpenAs()).toBe("terminal");
    // It opens that way again while the page lives.
    cleanup();
    await open();
    expect(conversation()).not.toBeNull();
    expect(sent("ticket")).toHaveLength(1);
  });

  it("with nothing to show the terminal stays and the page says why", async () => {
    wire.srv.turns = [];
    await open();
    fireEvent.click(screen.getByTestId("to-conversation"));
    await settle();
    expect(terminal()).not.toBeNull();
    expect(sent("ticket")).toHaveLength(1);
    expect(toast.info).toHaveBeenCalledWith(NOTHING_TO_SHOW);
  });
});
