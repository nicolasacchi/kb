// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

const liveMock = vi.hoisted(() => vi.fn());
const convMock = vi.hoisted(() => vi.fn());
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: liveMock }));
vi.mock("../../hooks/useConversation", () => ({ useConversation: convMock }));

import { NeedsYouBanner, resetNeedsDismissedForTests } from "./NeedsYouBanner";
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

function mount(sid: string | undefined, onJump = vi.fn(), presumed = false) {
  const ui = () => (
    <TermRailContext.Provider value={{ termId: "t1", harness: "claude", sid, presumed }}>
      <NeedsYouBanner onJump={onJump} />
    </TermRailContext.Provider>
  );
  const r = render(ui());
  // A fresh element each time: re-rendering the identical element would bail out.
  return { ...r, onJump, again: () => r.rerender(ui()) };
}

beforeEach(() => {
  convMock.mockReturnValue({ data: undefined });
});
afterEach(() => {
  cleanup();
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

  it("renders the capture question as a text node with options and the capture caption", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    const evil = "<img src=x onerror=alert(1)>";
    convMock.mockReturnValue(okConv(evil));
    const { container } = mount("sid-1");
    const banner = screen.getByTestId("needs-you");
    expect(banner.getAttribute("data-source")).toBe("capture");
    expect(banner.getAttribute("data-kind")).toBe("question");
    // DK-TERM-B: the closed strip is one line; Show opens the full card.
    expect(screen.queryByTestId("needs-you-text")).toBeNull();
    fireEvent.click(screen.getByTestId("needs-you-toggle"));
    expect(screen.getByTestId("needs-you-text").textContent).toBe(evil);
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByTestId("needs-you-options").textContent).toBe("a / b");
    expect(screen.getByTestId("needs-you-fresh").textContent).toBe("From the last capture");
    // The shared Notice strip announces itself (warn tone).
    expect(banner.getAttribute("role")).toBe("alert");
  });

  it("beat text with a tool chip and the pending-capture caption", () => {
    liveMock.mockReturnValue({ rows: [blockedRow({ detail_reason: "needs your permission", blocked_tool: "Bash", last_line: "ran ls" })], loading: false });
    mount("sid-1");
    expect(screen.getByTestId("needs-you").getAttribute("data-source")).toBe("beat");
    fireEvent.click(screen.getByTestId("needs-you-toggle"));
    expect(screen.getByTestId("needs-you-text").textContent).toBe("needs your permission");
    expect(screen.getByTestId("needs-you-tool").textContent).toBe("Bash");
    expect(screen.getByTestId("needs-you-last").textContent).toBe("ran ls");
    expect(screen.getByTestId("needs-you-fresh").textContent).toBe("Question text appears after the next capture");
  });

  it("the pending request is the line and the card's text, and the card says where it came from", () => {
    const request = { kind: "permission", tool: "Bash", summary: "Run cargo test" };
    liveMock.mockReturnValue({ rows: [blockedRow({ request, blocked_tool: "Bash" })], loading: false });
    mount("sid-1");
    expect(screen.getByTestId("needs-you-line").textContent).toBe("Permission \u00b7 Run cargo test");
    fireEvent.click(screen.getByTestId("needs-you-toggle"));
    expect(screen.getByTestId("needs-you-text").textContent).toBe("Run cargo test");
    expect(screen.getByTestId("needs-you-fresh").textContent).toBe("Reported live by the session");
  });

  it("DK-TERM-B desktop: one Notice line 'Question - first line', Show and Show in Conversation, no Dismiss", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    convMock.mockReturnValue(okConv("First line\nsecond line"));
    mount("sid-1");
    const banner = screen.getByTestId("needs-you");
    expect(banner.classList.contains("kb-notice")).toBe(true);
    expect(banner.classList.contains("kb-notice--warn")).toBe(true);
    expect(banner.getAttribute("aria-label")).toBe("Needs you");
    expect(screen.getByTestId("needs-you-line").textContent).toBe("Question \u00b7 First line");
    expect(screen.getByTestId("needs-you-toggle").textContent).toBe("Show");
    expect(screen.getByTestId("needs-you-jump").textContent).toBe("Show in Conversation");
    expect(screen.queryByTestId("needs-you-dismiss")).toBeNull();
    expect(screen.queryByText("Dismiss")).toBeNull();
    expect(banner.classList.contains("kb-needs--phone")).toBe(false);
  });

  it("DK-TERM-B desktop: Show opens the card in flow after the strip, Hide closes it, the strip itself is unchanged", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    convMock.mockReturnValue(okConv("Which one?"));
    mount("sid-1");
    const strip = screen.getByTestId("needs-you");
    const before = strip.outerHTML.replace(/ data-expanded="[01]"/, "").replace(/aria-expanded="(true|false)"/, "").replace(/>(Show|Hide)</, "><");
    fireEvent.click(screen.getByTestId("needs-you-toggle"));
    expect(screen.getByTestId("needs-you-toggle").getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("needs-you-toggle").textContent).toBe("Hide");
    const card = screen.getByTestId("needs-you-text").closest("section")!;
    expect(card.previousElementSibling).toBe(strip);
    expect(card.parentElement).toBe(strip.parentElement);
    const after = strip.outerHTML.replace(/ data-expanded="[01]"/, "").replace(/aria-expanded="(true|false)"/, "").replace(/>(Show|Hide)</, "><");
    expect(after).toBe(before);
    fireEvent.click(screen.getByTestId("needs-you-toggle"));
    expect(screen.queryByTestId("needs-you-text")).toBeNull();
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

  it("the jump button calls onJump", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    const { onJump } = mount("sid-1");
    fireEvent.click(screen.getByTestId("needs-you-jump"));
    expect(onJump).toHaveBeenCalledTimes(1);
  });

  it("the conversation query is enabled only while blocked", () => {
    liveMock.mockReturnValue({ rows: [blockedRow({ blocked: false })], loading: false });
    mount("sid-1");
    expect(convMock).toHaveBeenLastCalledWith(undefined);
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

  it("Show expands to the full card with every existing test id; Hide collapses it again", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    convMock.mockReturnValue(okConv("Which one?"));
    const { onJump } = mount("sid-1");
    fireEvent.click(screen.getByTestId("needs-you-toggle"));
    expect(screen.getByTestId("needs-you").getAttribute("data-expanded")).toBe("1");
    expect(screen.getByTestId("needs-you-toggle").getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByTestId("needs-you-text").textContent).toBe("Which one?");
    expect(screen.getByTestId("needs-you-options").textContent).toBe("a / b");
    expect(screen.getByTestId("needs-you-fresh")).toBeTruthy();
    fireEvent.click(screen.getByTestId("needs-you-jump"));
    expect(onJump).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId("needs-you-toggle"));
    expect(screen.queryByTestId("needs-you-text")).toBeNull();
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

describe("NeedsYouBanner on desktop (DK-TERM-B)", () => {
  beforeEach(() => phone(false));

  it("is one Notice line with Show and the jump, no Dismiss; the full card only after Show", () => {
    liveMock.mockReturnValue({ rows: [blockedRow()], loading: false });
    convMock.mockReturnValue(okConv("Which one?"));
    mount("sid-1");
    expect(screen.queryByTestId("needs-you-text")).toBeNull();
    expect(screen.getByTestId("needs-you-line").textContent).toBe("Question \u00b7 Which one?");
    expect(screen.getByTestId("needs-you-jump")).toBeTruthy();
    expect(screen.getByTestId("needs-you-toggle")).toBeTruthy();
    expect(screen.queryByTestId("needs-you-dismiss")).toBeNull();
    fireEvent.click(screen.getByTestId("needs-you-toggle"));
    expect(screen.getByTestId("needs-you-text").textContent).toBe("Which one?");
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
