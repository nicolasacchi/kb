// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

const liveMock = vi.hoisted(() => vi.fn());
const convMock = vi.hoisted(() => vi.fn());
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: liveMock }));
vi.mock("../../hooks/useConversation", () => ({ useConversation: convMock }));
/** What the check at a press finds, and what the Dispatch board has. */
const wire = vi.hoisted(() => ({ asks: vi.fn(), boardAct: null as string | null, readBoard: vi.fn(), info: vi.fn() }));
vi.mock("../attach/attach", () => ({ agentAsks: (...a: unknown[]) => wire.asks(...a) }));
vi.mock("../../hooks/useDispatch", () => ({ useBoardAsk: () => wire.boardAct, readBoardAsk: (...a: unknown[]) => wire.readBoard(...a) }));
vi.mock("../../lib/toast", () => ({ toast: { info: wire.info, ok: vi.fn(), err: vi.fn() } }));

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import { LIVE_SESSIONS_KEY } from "../../lib/liveSessionsKey";
import { dropFocusIntent, useFocusIntent } from "../focusIntent";
import { NeedsYouBanner, askedAt, resetNeedsDismissedForTests } from "./NeedsYouBanner";
import { TermRailContext } from "../rail/context";
import { makeSnooze } from "../../lib/snooze";
import { __resetSnoozes, addSnooze, removeSnooze } from "../../lib/snoozeStore";
import type { LiveStatusRow } from "../../api/sessions";

// Node's process without Node's typings, which this app does not have.
const { process: proc } = globalThis as unknown as {
  process: { cwd(): string; getBuiltinModule(id: "node:fs"): { readFileSync(path: string, enc: "utf8"): string } };
};
/** The strip's stylesheet as text (vitest gives an imported one no rules). */
const NEEDS_CSS = proc.getBuiltinModule("node:fs").readFileSync(`${proc.cwd()}/src/terminal/needs/needsYou.css`, "utf8");

const SINCE = 1_700_000_000;
const blockedRow = (over: Record<string, unknown> = {}) => ({ session_id: "sid-1", blocked: true, blocked_since_unix: SINCE, ...over });
const okConv = (q: string, gen = `${SINCE + 1}-1`) => ({
  data: {
    kind: "ok",
    kb: "demo",
    conversation: {
      schema: "conversation/1", total: 1, from: 1, next_cursor: null, capture_gen: gen, unchanged: false,
      rows: [{ n: 1, id: "t-1", ts: null, prompt: "p", answer: null, asks: [{ kind: "ask", q, options: ["a", "b"], answer: null, pending: true }], commits: [], files_touched: 0, errors: 0, subagents: { n: 0, errors: 0 } }],
    },
  },
});

/** The terminal under the bar: it takes the keyboard when it is asked to, as the panel does. */
function Terminal() {
  useFocusIntent("t1", true, () => document.getElementById("term")?.focus());
  return <textarea id="term" className="xterm-helper-textarea" />;
}
function Where() {
  const l = useLocation();
  return <i data-testid="where">{`${l.pathname}${l.search}`}</i>;
}

function mount(sid: string | undefined, onJump = vi.fn(), presumed = false) {
  const qc = new QueryClient();
  const rows = (): unknown[] => (liveMock() as { rows: Array<Record<string, unknown>> }).rows.map((r) => ({ term: "t1", ...r }));
  qc.setQueryData(LIVE_SESSIONS_KEY, rows());
  const onTerminal = vi.fn();
  const ui = () => (
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid, presumed }}>
          <NeedsYouBanner onJump={onJump} onTerminal={onTerminal} />
          <Terminal />
        </TermRailContext.Provider>
        <Where />
      </MemoryRouter>
    </QueryClientProvider>
  );
  const r = render(ui());
  // A fresh element each time: re-rendering the identical element would bail out.
  const again = (): void => {
    qc.setQueryData(LIVE_SESSIONS_KEY, rows());
    r.rerender(ui());
  };
  return { ...r, onJump, onTerminal, again };
}

/** Press it as a person does, with the focus on it, and let the check end. */
async function press(id: string): Promise<void> {
  const el = screen.getByTestId(id);
  el.focus();
  await act(async () => {
    fireEvent.click(el, { detail: 1 });
    // The check is a few promises long; no clock, which a test may have stopped.
    for (let i = 0; i < 25; i += 1) await Promise.resolve();
  });
}
const hasKeyboard = (): boolean => document.activeElement?.id === "term";

beforeEach(() => {
  convMock.mockReturnValue({ data: undefined });
  wire.asks.mockReset().mockResolvedValue(true);
  wire.readBoard.mockReset().mockResolvedValue(null);
  wire.info.mockReset();
  wire.boardAct = null;
});
afterEach(() => {
  cleanup();
  dropFocusIntent();
  resetNeedsDismissedForTests();
  vi.unstubAllGlobals();
  liveMock.mockReset();
  convMock.mockReset();
});

describe("NeedsYouBanner", () => {
  it("BINDFIX: a presumed (hinted) session never raises the banner, even while blocked", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    mount("sid-1", vi.fn(), true);
    expect(screen.queryByTestId("needs-you")).toBeNull();
    cleanup();
    mount("sid-1");
    expect(screen.getByTestId("needs-you")).toBeTruthy();
  });

  it("desktop: the captured question is one line of plain text, whole in its title", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    const evil = "<img src=x onerror=alert(1)>";
    convMock.mockReturnValue(okConv(`${evil}\nsecond line`));
    const { container } = mount("sid-1");
    const banner = screen.getByTestId("needs-you");
    expect(banner.getAttribute("data-source")).toBe("capture");
    expect(banner.getAttribute("data-kind")).toBe("question");
    expect(screen.getByTestId("needs-you-line").textContent).toBe(`Question \u00b7 ${evil}`);
    expect(container.querySelector("img")).toBeNull();
    expect(banner.getAttribute("title")).toBe(`Question\n${evil}\nsecond line\na / b`);
    // The shared Notice strip announces itself (warn tone).
    expect(banner.getAttribute("role")).toBe("alert");
    expect(banner.classList.contains("kb-notice--warn")).toBe(true);
    // No card, no Show, no Dismiss.
    for (const id of ["needs-you-toggle", "needs-you-text", "needs-you-dismiss"]) expect(screen.queryByTestId(id)).toBeNull();
    expect(screen.getByTestId("needs-you-go").textContent).toBe("Go to the question");
    expect(screen.getByTestId("needs-you-jump").textContent).toBe("Show in Conversation");
  });

  it("desktop: who asks stands in the line", () => {
    const request = { kind: "permission", tool: "Bash", summary: "Run cargo test", asked_by: "judge" };
    liveMock.mockReturnValue({ rows: [blockedRow({ request, harness: "claude" })], loading: false });
    mount("sid-1");
    expect(screen.getByTestId("needs-you-line").textContent).toBe('The helper "judge" of Claude wants to run a command. \u00b7 Run cargo test');
  });

  it("is absent with no sid, no row, or an unblocked row", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    mount(undefined);
    expect(screen.queryByTestId("needs-you")).toBeNull();
    cleanup();
    liveMock.mockReturnValue({ rows: [blockedRow({ session_id: "other" })], loading: false });
    mount("sid-1");
    expect(screen.queryByTestId("needs-you")).toBeNull();
    cleanup();
    liveMock.mockReturnValue({ rows: [blockedRow({ blocked: false })], loading: false });
    mount("sid-1");
    expect(screen.queryByTestId("needs-you")).toBeNull();
  });

  it("unmounts when the row flips unblocked", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    const { again } = mount("sid-1");
    expect(screen.getByTestId("needs-you")).toBeTruthy();
    liveMock.mockReturnValue({ rows: [blockedRow({ blocked: false })], loading: false });
    again();
    expect(screen.queryByTestId("needs-you")).toBeNull();
  });

  it("the conversation query is enabled only while blocked", () => {
    liveMock.mockReturnValue({ rows: [blockedRow({ blocked: false })], loading: false });
    mount("sid-1");
    expect(convMock).not.toHaveBeenCalled();
    cleanup();
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    mount("sid-1");
    expect(convMock).toHaveBeenLastCalledWith("sid-1");
  });
});

// PHONEMIN: on a phone the banner is ONE line by default, expands on Show, and is dismissable per ask.
function phone(on: boolean): void {
  vi.stubGlobal(
    "matchMedia",
    (q: string) => ({ matches: on, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
  );
}

describe("NeedsYouBanner on a phone", () => {
  beforeEach(() => phone(true));

  it("starts collapsed: one line 'Question - first line', Show and Dismiss, no card body", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    convMock.mockReturnValue(okConv("First line\nsecond line"));
    mount("sid-1");
    expect(screen.getByTestId("needs-you").getAttribute("data-expanded")).toBe("0");
    expect(screen.getByTestId("needs-you-line").textContent).toBe("Question \u00b7 First line");
    expect(screen.getByTestId("needs-you-toggle").getAttribute("aria-expanded")).toBe("false");
    expect(screen.getByTestId("needs-you-toggle").textContent).toBe("Show");
    expect(screen.getByTestId("needs-you-dismiss")).toBeTruthy();
    expect(screen.queryByTestId("needs-you-text")).toBeNull();
    expect(screen.queryByTestId("needs-you-jump")).toBeNull();
  });

  it("Show expands to the full card with every existing test id; Hide collapses it again", async () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    convMock.mockReturnValue(okConv("Which one?"));
    const { onJump } = mount("sid-1");
    await press("needs-you-toggle");
    expect(screen.getByTestId("needs-you").getAttribute("data-expanded")).toBe("1");
    expect(screen.getByTestId("needs-you-toggle").getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("needs-you-text").textContent).toBe("Which one?");
    expect(screen.getByTestId("needs-you-options").textContent).toBe("a / b");
    expect(screen.getByTestId("needs-you-fresh")).toBeTruthy();
    await press("needs-you-jump");
    expect(onJump).toHaveBeenCalledTimes(1);
    await press("needs-you-toggle");
    expect(screen.queryByTestId("needs-you-text")).toBeNull();
  });

  it("a permission's card has its sentence, no answers and its last line, says where the text came from, and offers no Conversation", async () => {
    const rows = [
      [{ detail_reason: "needs your permission", blocked_tool: "Bash", last_line: "ran ls" }, "", "Question text appears after the next capture"],
      [{ request: { kind: "permission", tool: "Bash", summary: "Run cargo test" }, last_line: "ran ls" }, "Run cargo test", "Reported live by the session"],
    ] as const;
    for (const [over, text, fresh] of rows) {
      liveMock.mockReturnValue({ rows: [blockedRow({ ...over, harness: "claude" })], loading: false });
      // The capture's own question is another one: a permission stands in front of it.
      convMock.mockReturnValue(okConv("An old question?"));
      mount("sid-1");
      await press("needs-you-toggle");
      expect(screen.getByTestId("needs-you-text").textContent).toBe(text);
      expect(screen.getByTestId("perm-says").textContent).toBe("Claude wants to run a command.");
      expect(screen.queryByTestId("answer-keys")).toBeNull();
      expect(screen.getByTestId("needs-you-last").textContent).toBe("ran ls");
      expect(screen.getByTestId("needs-you-fresh").textContent).toBe(fresh);
      expect(screen.queryByTestId("needs-you-jump")).toBeNull();
      cleanup();
    }
  });

  it("Show on a question that was answered opens nothing and says so once", async () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    wire.asks.mockResolvedValue(false);
    mount("sid-1");
    await press("needs-you-toggle");
    expect(wire.info).toHaveBeenCalledExactlyOnceWith("Already answered");
    expect(screen.queryByTestId("needs-you")).toBeNull();
  });

  it("a dismissed question stays away when the connection is lost", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    const { again } = mount("sid-1");
    fireEvent.click(screen.getByTestId("needs-you-dismiss"));
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false, error: true });
    again();
    expect(screen.queryByTestId("needs-you")).toBeNull();
  });

  it("Dismiss hides it for that ask only; a different ask shows again; it stays hidden after unblock-then-block", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    convMock.mockReturnValue(okConv("Ask one?"));
    const { again } = mount("sid-1");
    fireEvent.click(screen.getByTestId("needs-you-dismiss"));
    expect(screen.queryByTestId("needs-you")).toBeNull();
    // Unblocked, then the SAME ask blocks again: still dismissed.
    liveMock.mockReturnValue({ rows: [blockedRow({ blocked: false })], loading: false });
    again();
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    again();
    expect(screen.queryByTestId("needs-you")).toBeNull();
    // A new ask (different text) shows again, collapsed.
    convMock.mockReturnValue(okConv("Ask two?"));
    again();
    expect(screen.getByTestId("needs-you-line").textContent).toBe("Question \u00b7 Ask two?");
    // A later block of the same session (another start time) is another ask too.
    cleanup();
    resetNeedsDismissedForTests();
    convMock.mockReturnValue(okConv("Ask one?", `${SINCE + 100}-1`));
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    mount("sid-1");
    fireEvent.click(screen.getByTestId("needs-you-dismiss"));
    cleanup();
    liveMock.mockReturnValue({ rows: [blockedRow({ blocked_since_unix: SINCE + 50 })], loading: false });
    convMock.mockReturnValue(okConv("Ask one?", `${SINCE + 100}-1`));
    mount("sid-1");
    expect(screen.getByTestId("needs-you")).toBeTruthy();
  });

  it("is out of sight while the conversation view or the More sheet is open over the terminal, and back after", () => {
    const style = document.createElement("style");
    style.textContent = NEEDS_CSS;
    document.head.append(style);
    try {
      liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
      mount("sid-1");
      const display = (): string => getComputedStyle(screen.getByTestId("needs-you")).display;
      expect(display()).toBe("flex");
      for (const cls of ["kb-term-phone__conv", "kb-term-more"]) {
        const over = document.createElement("div");
        over.className = cls;
        document.body.append(over);
        expect(display(), cls).toBe("none");
        over.remove();
        expect(display(), cls).toBe("flex");
      }
    } finally {
      style.remove();
    }
  });

  it("the dismissal is browser memory only: nothing is written to storage", () => {
    const set = vi.spyOn(Storage.prototype, "setItem");
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    convMock.mockReturnValue(okConv("Ask?"));
    mount("sid-1");
    fireEvent.click(screen.getByTestId("needs-you-dismiss"));
    expect(set).not.toHaveBeenCalled();
    set.mockRestore();
  });
});

describe("ASKBAR: what a press on the computer's bar does", () => {
  beforeEach(() => phone(false));
  const permission = { blocked_tool: "Bash", request: { kind: "permission", tool: "Bash", summary: "Run cargo test" } };

  it("a permission has one button, which gives the terminal the keyboard", async () => {
    liveMock.mockReturnValue({ rows: [blockedRow(permission)], loading: false });
    convMock.mockReturnValue(okConv("Which one?"));
    const { onJump, onTerminal } = mount("sid-1");
    expect(screen.queryByTestId("needs-you-jump")).toBeNull();
    await press("needs-you-go");
    expect(hasKeyboard()).toBe(true);
    expect(onTerminal).toHaveBeenCalledTimes(1);
    expect(onJump).not.toHaveBeenCalled();
    expect(wire.info).not.toHaveBeenCalled();
  });

  it("a question in a fresh capture is shown in the conversation; one in an old capture has no such button", async () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    convMock.mockReturnValue(okConv("Which one?"));
    const { onJump } = mount("sid-1");
    await press("needs-you-jump");
    expect(onJump).toHaveBeenCalledTimes(1);
    cleanup();
    convMock.mockReturnValue(okConv("Which one?", `${SINCE - 1}-1`));
    mount("sid-1");
    expect(screen.queryByTestId("needs-you-jump")).toBeNull();
    expect(screen.getByTestId("needs-you-go")).toBeTruthy();
  });

  it.each(["needs-you-go", "needs-you-jump"])("%s after the answer: no panel, \"Already answered\", no bar, and the terminal has the keyboard", async (id) => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    convMock.mockReturnValue(okConv("Which one?"));
    wire.asks.mockResolvedValue(false);
    const { onJump, onTerminal } = mount("sid-1");
    await press(id);
    expect(onJump).not.toHaveBeenCalled();
    expect(onTerminal).not.toHaveBeenCalled();
    expect(wire.info).toHaveBeenCalledExactlyOnceWith("Already answered");
    expect(screen.queryByTestId("needs-you")).toBeNull();
    expect(hasKeyboard()).toBe(true);
  });

  it("a question that its row goes on asking comes back: the look can have been wrong", async () => {
    vi.useFakeTimers();
    try {
      liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
      wire.asks.mockResolvedValue(false);
      mount("sid-1");
      await press("needs-you-go");
      expect(screen.queryByTestId("needs-you")).toBeNull();
      await act(async () => void (await vi.advanceTimersByTimeAsync(10_000)));
      expect(screen.getByTestId("needs-you")).toBeTruthy();
    } finally {
      vi.useRealTimers();
    }
  });

  it("a new question that comes while the old one is checked is not taken for answered", async () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    let end: (asks: boolean) => void = () => undefined;
    wire.asks.mockReturnValue(new Promise<boolean>((r) => (end = r)));
    const { again } = mount("sid-1");
    await press("needs-you-go");
    liveMock.mockReturnValue({ rows: [blockedRow({ blocked_since_unix: SINCE + 9 })], loading: false });
    again();
    await act(async () => {
      end(false);
      for (let i = 0; i < 25; i += 1) await Promise.resolve();
    });
    expect(screen.getByTestId("needs-you")).toBeTruthy();
  });

  it("the next question of the session shows the bar again", async () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    wire.asks.mockResolvedValue(false);
    const { again } = mount("sid-1");
    await press("needs-you-go");
    expect(screen.queryByTestId("needs-you")).toBeNull();
    liveMock.mockReturnValue({ rows: [blockedRow({ blocked_since_unix: SINCE + 9 })], loading: false });
    again();
    expect(screen.getByTestId("needs-you")).toBeTruthy();
  });

  it("a check that takes too long does not hold the person up, and a second press meanwhile is nothing", async () => {
    vi.useFakeTimers();
    try {
      liveMock.mockReturnValue({ rows: [blockedRow(permission)], loading: false });
      wire.asks.mockReturnValue(new Promise(() => {}));
      const { onTerminal } = mount("sid-1");
      await press("needs-you-go");
      expect(screen.getByTestId("needs-you-go").getAttribute("aria-busy")).toBe("true");
      await press("needs-you-go");
      expect(wire.asks).toHaveBeenCalledTimes(1);
      expect(onTerminal).not.toHaveBeenCalled();
      await act(async () => void (await vi.advanceTimersByTimeAsync(1_000)));
      expect(onTerminal).toHaveBeenCalledTimes(1);
      expect(hasKeyboard()).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("a bar that goes from under the keyboard gives it to the terminal; one that did not have it moves nothing", async () => {
    for (const held of [true, false]) {
      liveMock.mockReturnValue({ rows: [blockedRow(permission)], loading: false });
      const { again } = mount("sid-1");
      if (held) screen.getByTestId("needs-you-go").focus();
      liveMock.mockReturnValue({ rows: [blockedRow({ blocked: false })], loading: false });
      await act(async () => {
        again();
        await Promise.resolve();
      });
      expect(screen.queryByTestId("needs-you")).toBeNull();
      expect(hasKeyboard()).toBe(held);
      cleanup();
    }
  });

  it("says how many more wait", () => {
    for (const [asks_more, text] of [[1, "and 1 more"], [3, "and 3 more"]] as const) {
      liveMock.mockReturnValue({ rows: [blockedRow({ ...permission, asks_more })], loading: false });
      mount("sid-1");
      expect(screen.getByTestId("needs-you-more").textContent).toBe(text);
      cleanup();
    }
    liveMock.mockReturnValue({ rows: [blockedRow({ ...permission, asks_more: 0 })], loading: false });
    mount("sid-1");
    expect(screen.queryByTestId("needs-you-more")).toBeNull();
  });

  it("when kb is not sure: other words, a quiet tone, and a look at the terminal", () => {
    liveMock.mockReturnValue({ rows: [blockedRow({ asks_unsure: true })], loading: false });
    convMock.mockReturnValue(okConv("Which one?"));
    mount("sid-1");
    const banner = screen.getByTestId("needs-you");
    expect(screen.getByTestId("needs-you-line").textContent).toBe("May still be waiting for you \u00b7 Which one?");
    expect(banner.classList.contains("kb-notice--info")).toBe(true);
    expect(banner.getAttribute("role")).toBe("status");
    expect(screen.getByTestId("needs-you-go").textContent).toBe("Look at the terminal");
    expect(screen.queryByTestId("needs-you-jump")).toBeNull();
  });

  it("when the live read failed: only when it asked, and no button", () => {
    const at = new Date(2026, 0, 5, 14, 5);
    liveMock.mockReturnValue({ rows: [blockedRow({ blocked_since_unix: at.getTime() / 1000 })], loading: false, error: true });
    mount("sid-1");
    expect(screen.getByTestId("needs-you-line").textContent).toMatch(/^Not connected\. It asked at (2026-01-05 )?14:05\.$/);
    expect(screen.queryAllByRole("button")).toHaveLength(0);
    expect(askedAt(at.getTime() / 1000, at.getTime() + 60_000)).toBe("It asked at 14:05.");
    expect(askedAt(at.getTime() / 1000, at.getTime() + 86_400_000)).toBe("It asked at 2026-01-05 14:05.");
    expect(askedAt(undefined, 0)).toBe("It asked earlier.");
  });

  it("while the Dispatch board has the question its one button opens the board at that card", async () => {
    liveMock.mockReturnValue({ rows: [blockedRow(permission)], loading: false });
    wire.boardAct = "d-7";
    wire.readBoard.mockResolvedValue("d-7");
    mount("sid-1");
    expect(screen.getAllByRole("button")).toHaveLength(1);
    expect(screen.getByTestId("needs-you-dispatch").textContent).toBe("Answer on Dispatch");
    await press("needs-you-dispatch");
    expect(screen.getByTestId("where").textContent).toBe("/dispatch?act=d-7");
    // The screen shows no question while the board has it: it is not asked about.
    expect(wire.asks).not.toHaveBeenCalled();
  });

  it("a card that left the board meanwhile: the board is not opened", async () => {
    liveMock.mockReturnValue({ rows: [blockedRow(permission)], loading: false });
    wire.boardAct = "d-7";
    wire.asks.mockResolvedValue(false);
    mount("sid-1");
    await press("needs-you-dispatch");
    expect(screen.getByTestId("where").textContent).toBe("/");
    expect(wire.info).toHaveBeenCalledExactlyOnceWith("Already answered");
  });
});

// SNOOZE - no banner while the bound session is snoozed; it returns on wake.
describe("NeedsYouBanner and snooze", () => {
  it("is hidden while snoozed and back after unsnooze", () => {
    localStorage.clear();
    __resetSnoozes();
    const r = blockedRow({ detail_reason: "needs your permission", blocked_tool: "Bash" });
    liveMock.mockReturnValue({ rows: [r], loading: false });
    mount("sid-1");
    expect(screen.getByTestId("needs-you")).toBeTruthy();
    act(() => addSnooze(makeSnooze(r as unknown as LiveStatusRow, "15m", Date.now())));
    expect(screen.queryByTestId("needs-you")).toBeNull();
    act(() => removeSnooze("sid-1"));
    expect(screen.getByTestId("needs-you")).toBeTruthy();
    __resetSnoozes();
  });
});
