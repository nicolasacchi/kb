// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactElement } from "react";

const h = vi.hoisted(() => ({
  sendText: vi.fn(),
  pressEnter: vi.fn(),
  add: vi.fn(),
  toastErr: vi.fn(),
  toastInfo: vi.fn(),
  refocus: vi.fn(),
  focusPane: vi.fn(),
  phone: { on: false },
  live: { rows: [] as unknown[] },
  terms: { rows: [] as unknown[], loading: false },
}));
vi.mock("../../../lib/toast", () => ({ toast: { err: h.toastErr, ok: vi.fn(), info: h.toastInfo } }));
vi.mock("../../../components/ConfirmProvider", () => ({ useConfirmOptional: () => vi.fn(async () => true) }));
vi.mock("../../../hooks/useIsMobile", () => ({ usePhonePanel: () => h.phone.on }));
vi.mock("../../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: h.live.rows, loading: false }) }));
vi.mock("../../useTerms", () => ({ useTerms: () => ({ terms: h.terms.rows, isLoading: h.terms.loading, isError: false }) }));
vi.mock("../../commands/palette/CommandList", () => ({ refocusTermInput: h.refocus }));
vi.mock("../../commands/palette/sendEntry", () => ({ focusTerminalPane: h.focusPane }));
vi.mock("../../prompts/usePrompts", () => ({ usePromptActions: () => ({ add: h.add }) }));
vi.mock("../../phone/driveApi", async (orig) => {
  const real = await orig<typeof import("../../phone/driveApi")>();
  return { ...real, sendText: h.sendText, pressEnter: h.pressEnter };
});

import type { ConvRow } from "../../../api/generated/ConvRow";
import { DriveError } from "../../phone/driveApi";
import { PromptsApiError } from "../../prompts/promptsApi";
import { PASTED_CAPTION } from "../now/NowQueueSeam";
import { BLOCKED_CAPTION } from "./resendModel";
import { FLATTENED_CAPTION } from "../../prompts/sendPrompt";
import { ResendActions } from "./ResendActions";
import { useResend } from "./useResend";

const FULL = `${"a".repeat(200)}\nsecond line`;
const row = (over: Partial<ConvRow> = {}): ConvRow => ({
  n: 3, id: "t-cccccccccccc", ts: null, prompt: "a".repeat(160), answer: "the   answer\nexcerpt <img src=x onerror=alert(1)>",
  asks: [], commits: [], files_touched: 0, errors: 0, subagents: { n: 0, errors: 0 }, ...over,
});

function Harness({ rows, slug = "demo" }: { rows: ConvRow[]; slug?: string | null }): ReactElement {
  const resend = useResend({ termId: "t1", harness: "omp", sid: "sid-1", projectSlug: slug });
  return (
    <div>
      {resend.state.ok ? null : <p data-testid="conv-resend-why">{resend.state.caption}</p>}
      {rows.map((r) => (
        <div key={r.id} data-testid="r">
          <ResendActions row={r} resend={resend} />
        </div>
      ))}
    </div>
  );
}

function turnsBody(text: string) {
  return { turns: [{ id: "t-c", ordinal: 3, role: "human", ts: null, sidechain: false, agent_id: null, items: [{ item: "Prose", text }], raw_lines: [] }] };
}
let fetchMock: ReturnType<typeof vi.fn>;
function stubView(status: number, body: unknown) {
  fetchMock = vi.fn(async () => ({ ok: status < 400, status, json: async () => body }));
  vi.stubGlobal("fetch", fetchMock);
}

beforeEach(() => {
  h.phone.on = false;
  h.live.rows = [{ session_id: "sid-1", blocked: false }];
  h.terms.rows = [{ id: "t1", pane_dead: false }];
  h.terms.loading = false;
  h.sendText.mockResolvedValue({ kind: "sent" });
  h.add.mockResolvedValue({});
  stubView(200, turnsBody(FULL));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  for (const m of [h.sendText, h.pressEnter, h.add, h.toastErr, h.toastInfo, h.refocus, h.focusPane]) m.mockReset();
});

const click = (id: string) => fireEvent.click(screen.getByTestId(id));

describe("Paste prompt", () => {
  it("pastes the FETCHED full text, flattened, once, without Enter", async () => {
    render(<Harness rows={[row()]} />);
    click("conv-paste-prompt");
    await waitFor(() => expect(h.sendText).toHaveBeenCalledTimes(1));
    const [drive, text, opts] = h.sendText.mock.calls[0] as [{ termId: string; viewer: unknown }, string, { enter: boolean }];
    expect(text).toBe(`${"a".repeat(200)} second line`);
    expect(text.length).toBeGreaterThan(160);
    expect(opts).toEqual({ enter: false });
    expect(drive.termId).toBe("t1");
    expect(drive.viewer).toBeNull();
    expect(h.pressEnter).not.toHaveBeenCalled();
    expect(await screen.findByTestId("conv-resend-note")).toHaveProperty("textContent", `${FLATTENED_CAPTION} (${200 + 1 + "second line".length} characters pasted)`);
    expect(String((fetchMock.mock.calls[0] as unknown[])[0])).toContain("fields=turns&turns=3..3");
    expect(h.focusPane).toHaveBeenCalledTimes(1);
  });

  it("the button says Paste full prompt only when the preview may be cut (at the server's 160 cap)", () => {
    const { unmount } = render(<Harness rows={[row()]} />);
    expect(screen.getByTestId("conv-paste-prompt").textContent).toBe("Paste full prompt");
    expect(screen.getByTestId("conv-paste-prompt").getAttribute("aria-label")).toBe("Paste the full prompt of turn 3 into the terminal");
    unmount();
    render(<Harness rows={[row({ prompt: "short" })]} />);
    expect(screen.getByTestId("conv-paste-prompt").textContent).toBe("Paste prompt");
    expect(screen.getByTestId("conv-paste-prompt").getAttribute("aria-label")).toBe("Paste the prompt of turn 3 into the terminal");
  });

  it("a single-line prompt gets the plain pasted caption", async () => {
    stubView(200, turnsBody("one line"));
    render(<Harness rows={[row()]} />);
    click("conv-paste-prompt");
    expect((await screen.findByTestId("conv-resend-note")).textContent).toBe(PASTED_CAPTION);
  });

  it("a failed full-prompt read toasts and pastes nothing (never the truncated preview)", async () => {
    stubView(500, {});
    render(<Harness rows={[row()]} />);
    click("conv-paste-prompt");
    await waitFor(() => expect(h.toastErr).toHaveBeenCalledWith("Could not load the full prompt"));
    expect(h.sendText).not.toHaveBeenCalled();
    expect(screen.queryByTestId("conv-resend-note")).toBeNull();
  });

  it("declined by the guard is silent", async () => {
    h.sendText.mockResolvedValue({ kind: "declined" });
    render(<Harness rows={[row()]} />);
    click("conv-paste-prompt");
    await waitFor(() => expect(h.sendText).toHaveBeenCalled());
    await waitFor(() => expect(screen.getByTestId("conv-paste-prompt").hasAttribute("disabled")).toBe(false));
    expect(screen.queryByTestId("conv-resend-note")).toBeNull();
    expect(h.toastErr).not.toHaveBeenCalled();
  });

  it("a DriveError toasts its detail and shows no caption", async () => {
    h.sendText.mockRejectedValue(new DriveError(409, null, "pane busy"));
    render(<Harness rows={[row()]} />);
    click("conv-paste-prompt");
    await waitFor(() => expect(h.toastErr).toHaveBeenCalledWith("pane busy"));
    expect(screen.queryByTestId("conv-resend-note")).toBeNull();
  });

  it("a prompt the route returns blank pastes nothing", async () => {
    stubView(200, turnsBody("   \n  "));
    render(<Harness rows={[row()]} />);
    click("conv-paste-prompt");
    await waitFor(() => expect(h.toastErr).toHaveBeenCalled());
    expect(h.sendText).not.toHaveBeenCalled();
  });

  it("a blank excerpt toasts Nothing to send and makes no request", async () => {
    render(<Harness rows={[row({ answer: " \n " })]} />);
    click("conv-paste-excerpt");
    await waitFor(() => expect(h.toastInfo).toHaveBeenCalledWith("Nothing to send"));
    expect(h.sendText).not.toHaveBeenCalled();
  });

  it("only one request at a time", async () => {
    let release: (v: unknown) => void = () => undefined;
    h.sendText.mockImplementation(() => new Promise((r) => (release = r)));
    render(<Harness rows={[row(), row({ n: 4, id: "t-dddddddddddd" })]} />);
    fireEvent.click(screen.getAllByTestId("conv-paste-prompt")[0]);
    await waitFor(() => expect(h.sendText).toHaveBeenCalled());
    for (const b of screen.getAllByTestId("conv-paste-prompt")) expect(b.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(screen.getAllByTestId("conv-paste-prompt")[1]);
    expect(h.sendText).toHaveBeenCalledTimes(1);
    release({ kind: "sent" });
    await screen.findAllByTestId("conv-resend-note");
  });

  it("the prompt text is never put in a toast, an attribute or markup", async () => {
    stubView(200, turnsBody("<img src=x onerror=alert(1)>"));
    const { container } = render(<Harness rows={[row()]} />);
    click("conv-paste-prompt");
    await screen.findByTestId("conv-resend-note");
    expect(container.querySelector("img")).toBeNull();
    expect(container.innerHTML).not.toContain("onerror");
    expect(JSON.stringify([h.toastErr.mock.calls, h.toastInfo.mock.calls])).not.toContain("onerror");
  });
});

describe("Paste excerpt", () => {
  it("pastes the displayed excerpt and never fetches", async () => {
    const { container } = render(<Harness rows={[row()]} />);
    click("conv-paste-excerpt");
    await waitFor(() => expect(h.sendText).toHaveBeenCalledTimes(1));
    expect(h.sendText.mock.calls[0][1]).toBe("the answer excerpt <img src=x onerror=alert(1)>");
    expect(h.sendText.mock.calls[0][2]).toEqual({ enter: false });
    expect(fetchMock).not.toHaveBeenCalled();
    expect(container.querySelector("img")).toBeNull();
    expect(h.pressEnter).not.toHaveBeenCalled();
  });

  it("is absent when there is no answer", () => {
    render(<Harness rows={[row({ answer: null })]} />);
    expect(screen.queryByTestId("conv-paste-excerpt")).toBeNull();
    expect(screen.getByTestId("conv-paste-prompt")).toBeTruthy();
  });
});

describe("gate", () => {
  it("blocked disables both paste buttons, shows one caption and sends nothing", () => {
    h.live.rows = [{ session_id: "sid-1", blocked: true }];
    render(<Harness rows={[row(), row({ n: 4, id: "t-dddddddddddd" })]} />);
    expect(screen.getAllByTestId("conv-resend-why")).toHaveLength(1);
    expect(screen.getByTestId("conv-resend-why").textContent).toBe(BLOCKED_CAPTION);
    for (const id of ["conv-paste-prompt", "conv-paste-excerpt"]) {
      for (const b of screen.getAllByTestId(id)) {
        expect(b.hasAttribute("disabled")).toBe(true);
        expect(b.getAttribute("aria-disabled")).toBe("true");
        fireEvent.click(b);
      }
    }
    expect(h.sendText).not.toHaveBeenCalled();
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("a terminal whose row is present and ended (dead pane, or stale) is not running", () => {
    for (const ended of [{ pane_dead: true }, { pane_dead: false, stale: true }]) {
      h.terms.rows = [{ id: "t1", ...ended }];
      const { unmount } = render(<Harness rows={[row()]} />);
      expect(screen.getByTestId("conv-resend-why").textContent).toBe("Terminal is not running");
      expect(screen.getByTestId("conv-paste-prompt").hasAttribute("disabled")).toBe(true);
      unmount();
    }
  });

  it("a terminals list still loading reads Loading terminal and waits", () => {
    h.terms.rows = [];
    h.terms.loading = true;
    render(<Harness rows={[row()]} />);
    expect(screen.getByTestId("conv-resend-why").textContent).toBe("Loading terminal...");
    expect(screen.getByTestId("conv-paste-prompt").hasAttribute("disabled")).toBe(true);
  });

  it("a row the settled list does not name is unknown, not gone: no caption, and the paste goes out", async () => {
    h.terms.rows = [];
    render(<Harness rows={[row({ prompt: "short" })]} />);
    expect(screen.queryByTestId("conv-resend-why")).toBeNull();
    expect(screen.getByTestId("conv-paste-excerpt").hasAttribute("disabled")).toBe(false);
    fireEvent.click(screen.getByTestId("conv-paste-excerpt"));
    await waitFor(() => expect(h.sendText).toHaveBeenCalledTimes(1));
  });

  it("a terminal that really is gone answers through the daemon: its refusal is shown, as for any failed paste", async () => {
    h.terms.rows = [];
    h.sendText.mockRejectedValue(new DriveError(404, null, "No such terminal"));
    render(<Harness rows={[row({ prompt: "short" })]} />);
    fireEvent.click(screen.getByTestId("conv-paste-excerpt"));
    await waitFor(() => expect(h.toastErr).toHaveBeenCalledWith("No such terminal"));
  });

  it("a session that becomes blocked while the prompt is being read sends nothing", async () => {
    let release: (v: unknown) => void = () => undefined;
    fetchMock = vi.fn(() => new Promise((r) => (release = r)));
    vi.stubGlobal("fetch", fetchMock);
    const { rerender } = render(<Harness rows={[row()]} />);
    click("conv-paste-prompt");
    await waitFor(() => expect(fetchMock).toHaveBeenCalled());
    h.live.rows = [{ session_id: "sid-1", blocked: true }];
    rerender(<Harness rows={[row()]} />);
    release({ ok: true, status: 200, json: async () => turnsBody("late") });
    await waitFor(() => expect(screen.getByTestId("conv-paste-prompt").getAttribute("aria-disabled")).toBe("true"));
    await new Promise((r) => setTimeout(r, 20));
    expect(h.sendText).not.toHaveBeenCalled();
  });
});

describe("Save to queue", () => {
  it("adds the raw multi-line text (not flattened) and says so", async () => {
    render(<Harness rows={[row()]} />);
    click("conv-save-queue");
    await waitFor(() => expect(h.add).toHaveBeenCalledWith(FULL));
    expect((await screen.findByTestId("conv-resend-note")).textContent).toBe("Saved to the queue");
    expect(h.sendText).not.toHaveBeenCalled();
  });

  it("is absent without a valid project slug", () => {
    render(<Harness rows={[row()]} slug={null} />);
    expect(screen.queryByTestId("conv-save-queue")).toBeNull();
    cleanup();
    render(<Harness rows={[row()]} slug="Bad Slug!" />);
    expect(screen.queryByTestId("conv-save-queue")).toBeNull();
  });

  it("over the cap shows the caption and makes no add", async () => {
    stubView(200, turnsBody("x".repeat(9000)));
    render(<Harness rows={[row()]} />);
    click("conv-save-queue");
    expect((await screen.findByTestId("conv-resend-note")).textContent).toBe("Too long for the queue");
    expect(h.add).not.toHaveBeenCalled();
  });

  it("a PromptsApiError shows its message", async () => {
    h.add.mockRejectedValue(new PromptsApiError(409, null, "queue is full", null));
    render(<Harness rows={[row()]} />);
    click("conv-save-queue");
    expect((await screen.findByTestId("conv-resend-note")).textContent).toBe("queue is full");
  });

  it("stays enabled while blocked or not live (saving is not sending)", () => {
    h.live.rows = [{ session_id: "sid-1", blocked: true }];
    render(<Harness rows={[row()]} />);
    expect(screen.getByTestId("conv-save-queue").hasAttribute("disabled")).toBe(false);
  });
});

describe("phone", () => {
  it("never takes focus: default-prevented pointer/mouse down, tabIndex -1, refocus after paste, no blur", async () => {
    h.phone.on = true;
    const blur = vi.spyOn(HTMLElement.prototype, "blur");
    render(<Harness rows={[row()]} />);
    // PHUICONV: Paste excerpt and Save to queue sit behind More on the phone.
    expect(screen.queryByTestId("conv-paste-excerpt")).toBeNull();
    expect(screen.queryByTestId("conv-save-queue")).toBeNull();
    // A press on Paste prompt is outside the menu (it would close it), so it is checked before More opens.
    for (const id of ["conv-paste-prompt", "conv-more"]) {
      expect(screen.getByTestId(id).getAttribute("tabindex")).toBe("-1");
      const d = new Event("pointerdown", { bubbles: true, cancelable: true });
      screen.getByTestId(id).dispatchEvent(d);
      expect(d.defaultPrevented).toBe(true);
    }
    fireEvent.click(screen.getByTestId("conv-more"));
    for (const id of ["conv-paste-excerpt", "conv-save-queue"]) {
      const b = screen.getByTestId(id);
      expect(b.getAttribute("tabindex")).toBe("-1");
      expect(b.getAttribute("type")).toBe("button");
      const down = new Event("pointerdown", { bubbles: true, cancelable: true });
      b.dispatchEvent(down);
      expect(down.defaultPrevented).toBe(true);
      const mouse = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
      b.dispatchEvent(mouse);
      expect(mouse.defaultPrevented).toBe(true);
    }
    click("conv-paste-excerpt");
    await waitFor(() => expect(h.refocus).toHaveBeenCalledTimes(1));
    expect(h.focusPane).not.toHaveBeenCalled();
    expect(blur).not.toHaveBeenCalled();
    blur.mockRestore();
  });

  it("desktop buttons stay in the tab order", () => {
    render(<Harness rows={[row()]} />);
    expect(screen.getByTestId("conv-paste-prompt").hasAttribute("tabindex")).toBe(false);
  });
});

describe("phone More menu closes (PHUIPOL1)", () => {
  const open = () => {
    h.phone.on = true;
    render(<Harness rows={[row()]} />);
    fireEvent.click(screen.getByTestId("conv-more"));
    expect(screen.getByTestId("conv-more-menu")).toBeTruthy();
  };
  const expanded = () => screen.getByTestId("conv-more").getAttribute("aria-expanded");

  it("closes after an action runs, and the action still runs once", async () => {
    open();
    click("conv-paste-excerpt");
    expect(screen.queryByTestId("conv-more-menu")).toBeNull();
    expect(expanded()).toBe("false");
    await waitFor(() => expect(h.sendText).toHaveBeenCalledTimes(1));
  });

  it("closes on Escape and returns focus to the trigger when focus was in the menu", () => {
    open();
    const item = screen.getByTestId("conv-paste-excerpt");
    item.focus();
    expect(document.activeElement).toBe(item);
    fireEvent.keyDown(item, { key: "Escape" });
    expect(screen.queryByTestId("conv-more-menu")).toBeNull();
    expect(expanded()).toBe("false");
    expect(document.activeElement).toBe(screen.getByTestId("conv-more"));
  });

  it("Escape does not reach a bubble-phase listener (it must not also close the sheet)", () => {
    open();
    const seen = vi.fn();
    window.addEventListener("keydown", seen);
    fireEvent.keyDown(document.body, { key: "Escape" });
    window.removeEventListener("keydown", seen);
    expect(screen.queryByTestId("conv-more-menu")).toBeNull();
    expect(seen).not.toHaveBeenCalled();
  });

  it("closes on a press outside, stays open on a press inside the menu or on the trigger", () => {
    open();
    fireEvent.pointerDown(screen.getByTestId("conv-more-menu"));
    expect(screen.getByTestId("conv-more-menu")).toBeTruthy();
    fireEvent.pointerDown(screen.getByTestId("conv-more"));
    expect(screen.getByTestId("conv-more-menu")).toBeTruthy();
    fireEvent.pointerDown(document.body);
    expect(screen.queryByTestId("conv-more-menu")).toBeNull();
    expect(expanded()).toBe("false");
  });

  it("a touch close never focuses the trigger (the soft keyboard stays up)", () => {
    open();
    const focus = vi.spyOn(HTMLElement.prototype, "focus");
    fireEvent.pointerDown(document.body);
    click("conv-more");
    click("conv-paste-excerpt");
    expect(focus).not.toHaveBeenCalled();
    focus.mockRestore();
  });

  it("removes its document listeners when it closes", () => {
    open();
    const rm = vi.spyOn(document, "removeEventListener");
    fireEvent.pointerDown(document.body);
    const removed = rm.mock.calls.map((c) => c[0]);
    expect(removed).toContain("keydown");
    expect(removed).toContain("pointerdown");
    rm.mockRestore();
  });

  it("the desktop row has no More menu", () => {
    h.phone.on = false;
    render(<Harness rows={[row()]} />);
    expect(screen.queryByTestId("conv-more")).toBeNull();
  });
});

describe("phone More long-press label (PHUIPOL1)", () => {
  it("names the control after 500 ms of a touch press", () => {
    vi.useFakeTimers();
    try {
      h.phone.on = true;
      render(<Harness rows={[row()]} />);
      const more = screen.getByTestId("conv-more");
      fireEvent.pointerDown(more, { pointerType: "touch", clientX: 5, clientY: 5 });
      act(() => {
        vi.advanceTimersByTime(500);
      });
      expect(screen.getByRole("status").textContent).toBe("More actions for turn 3");
    } finally {
      vi.useRealTimers();
    }
  });
});
