// @vitest-environment jsdom
// CONVRESEND — the gate the hook derives from the terminal's own row: a paste goes only into a
// terminal that is running, and a stale row (its holder does not answer) is not.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";

const h = vi.hoisted(() => ({
  terms: [] as unknown[],
  termsLoading: false,
  live: [] as unknown[],
  sendText: vi.fn(),
  confirm: vi.fn(async () => true),
}));
vi.mock("../../../lib/toast", () => ({ toast: { err: vi.fn(), ok: vi.fn(), info: vi.fn() } }));
vi.mock("../../../components/ConfirmProvider", () => ({ useConfirmOptional: () => h.confirm }));
vi.mock("../../../hooks/useIsMobile", () => ({ usePhonePanel: () => false }));
vi.mock("../../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: h.live, loading: false }) }));
vi.mock("../../useTerms", () => ({ useTerms: () => ({ terms: h.terms, isLoading: h.termsLoading, isError: false }) }));
vi.mock("../../commands/palette/sendEntry", () => ({ focusTerminalPane: vi.fn() }));
vi.mock("../../prompts/usePrompts", () => ({ usePromptActions: () => ({ add: vi.fn() }) }));
vi.mock("../../phone/driveApi", async (orig) => {
  const real = await orig<typeof import("../../phone/driveApi")>();
  return { ...real, sendText: h.sendText };
});

import type { ConvRow } from "../../../api/generated/ConvRow";
import { BLOCKED_CAPTION, LOADING_CAPTION, NOT_LIVE_CAPTION } from "./resendModel";
import { focusTerminalPane } from "../../commands/palette/sendEntry";
import { useResend } from "./useResend";

const row: ConvRow = {
  n: 3, id: "t-cccccccccccc", ts: null, prompt: "short prompt", answer: "an answer",
  asks: [], commits: [], files_touched: 0, errors: 0, subagents: { n: 0, errors: 0 },
};
const term = (over: Record<string, unknown> = {}) => ({ id: "t1", pane_dead: false, stale: false, ...over });
const run = () => renderHook(() => useResend({ termId: "t1", harness: "omp", sid: "sid-1", projectSlug: "demo" }));

beforeEach(() => {
  h.terms = [term()];
  h.termsLoading = false;
  h.live = [{ session_id: "sid-1", blocked: false }];
  h.sendText.mockReset().mockResolvedValue({ kind: "sent" });
});
afterEach(cleanup);

describe("useResend gate", () => {
  it("a running, unblocked terminal takes a paste", async () => {
    const { result } = run();
    expect(result.current.state).toEqual({ ok: true });
    await act(() => result.current.pasteExcerpt(row));
    expect(h.sendText).toHaveBeenCalledTimes(1);
  });

  it("the keyboard goes to the terminal after a paste, unless the operator has moved on meanwhile", async () => {
    const focus = vi.mocked(focusTerminalPane).mockClear();
    const { result } = run();
    await act(() => result.current.pasteExcerpt(row));
    expect(focus).toHaveBeenCalledTimes(1);
    const elsewhere = document.body.appendChild(document.createElement("input"));
    h.sendText.mockImplementation(async () => {
      elsewhere.focus();
      return { kind: "sent" };
    });
    await act(() => result.current.pasteExcerpt(row));
    expect(h.sendText).toHaveBeenCalledTimes(2);
    expect(focus).toHaveBeenCalledTimes(1);
    elsewhere.remove();
  });

  it("a stale terminal is not running: the gate says so and nothing is sent", async () => {
    h.terms = [term({ stale: true })];
    const { result } = run();
    expect(result.current.state).toEqual({ ok: false, caption: NOT_LIVE_CAPTION });
    await act(() => result.current.pasteExcerpt(row));
    await act(() => result.current.pastePrompt(row));
    expect(h.sendText).not.toHaveBeenCalled();
  });

  it("stale outranks blocked, exactly as a dead pane does", () => {
    h.live = [{ session_id: "sid-1", blocked: true }];
    h.terms = [term({ stale: true })];
    expect(run().result.current.state).toEqual({ ok: false, caption: NOT_LIVE_CAPTION });
    cleanup();
    h.terms = [term({ pane_dead: true })];
    expect(run().result.current.state).toEqual({ ok: false, caption: NOT_LIVE_CAPTION });
    cleanup();
    h.terms = [term()];
    expect(run().result.current.state).toEqual({ ok: false, caption: BLOCKED_CAPTION });
  });

  it("a row that is not in the list waits only while the list loads; after that it is unknown and does not block", async () => {
    h.terms = [];
    h.termsLoading = true;
    expect(run().result.current.state).toEqual({ ok: false, caption: LOADING_CAPTION });
    cleanup();
    h.termsLoading = false;
    const { result } = run();
    expect(result.current.state).toEqual({ ok: true });
    await act(() => result.current.pasteExcerpt(row));
    expect(h.sendText).toHaveBeenCalledTimes(1);
  });
});
