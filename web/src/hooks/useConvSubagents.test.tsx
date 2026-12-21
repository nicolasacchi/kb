// @vitest-environment jsdom
// SUBAG - the subagent strip's two reads: the right URLs, the merge of both answers, and a failed
// read leaving the other source's cards. The daemon is a fetch stub; every answer is invented.

import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { convSubagentsKey, useConvSubagents } from "./useConvSubagents";

const SID = "sid-1";
const VIEW_URL = `/api/sessions/${SID}/view?fields=subagents`;
const CARD_URL = `/api/sessions/${SID}/card`;

const VIEW = {
  grammar: "session-view/1",
  session_id: SID,
  kb: "demo",
  artifact_id: "abc123def456",
  turns_total: 0,
  turns_returned: 0,
  subagents: [
    { agent_id: "scout", files: 2, tokens: 1500, tool_calls: 9, errors: 0, truncated: false },
    { agent_id: "builder", files: 1, tokens: 300, tool_calls: 3, errors: 2, truncated: false },
  ],
};

const CARD = {
  schema: "kb-session-card/1",
  session_id: SID,
  kb: "demo",
  artifact_id: "abc123def456",
  children: {
    available: true,
    total: 1,
    items: [
      { session_id: "child-1", display_name: "Scout", started_at: 0, ended_at: 0, harness: "omp", files_edited_count: 0, tool_calls: 4, error_count: 1 },
    ],
  },
};

interface Daemon {
  /** Every request path+query, in order. */
  calls: string[];
}

function install(fail: { view?: boolean; card?: boolean } = {}): Daemon {
  const daemon: Daemon = { calls: [] };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request) => {
      const url = new URL(String(input), "http://x");
      daemon.calls.push(url.pathname + url.search);
      const isCard = url.pathname.endsWith("/card");
      if (isCard ? fail.card : fail.view) return { ok: false, status: 500, statusText: "Server Error", json: async () => ({}) };
      return { ok: true, status: 200, statusText: "OK", json: async () => (isCard ? CARD : VIEW) };
    }),
  );
  return daemon;
}

/** Both answers are in: the merged card leads (either read alone gives another first key). */
const MERGED_KEYS = ["s:child-1", "a:1:builder"];

function setup() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
  return { qc, wrapper };
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("useConvSubagents", () => {
  it("asks for the sidecar rows and the session card, once each, and merges them", async () => {
    const daemon = install();
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvSubagents(SID, true), { wrapper });
    await waitFor(() => expect(result.current.cards.map((c) => c.key)).toEqual(MERGED_KEYS));
    expect([...daemon.calls].sort()).toEqual([CARD_URL, VIEW_URL].sort());
    // The child session and the sidecar row of the same name are one card that opens the session.
    expect(result.current.cards).toEqual([
      { key: "s:child-1", name: "Scout", toolCalls: 4, errors: 1, tokens: 1500, files: 2, open: { kind: "session", sessionId: "child-1" } },
      { key: "a:1:builder", name: "builder", toolCalls: 3, errors: 2, tokens: 300, files: 1, open: { kind: "sidecar" } },
    ]);
    expect(result.current.reader).toEqual({ kb: "demo", artifactId: "abc123def456" });
  });

  it("holds the sidecar rows under the conversation key, so a capture refetches them with the turns", async () => {
    const daemon = install();
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useConvSubagents(SID, true), { wrapper });
    await waitFor(() => expect(result.current.cards.map((c) => c.key)).toEqual(MERGED_KEYS));
    expect(convSubagentsKey(SID)).toEqual(["sessions", "conversation", SID, "subagents"]);
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["sessions", "conversation", SID] });
    });
    await waitFor(() => expect(daemon.calls.filter((c) => c === VIEW_URL)).toHaveLength(2));
    expect(daemon.calls.filter((c) => c === CARD_URL)).toHaveLength(1);
  });

  it("a failed sidecar read leaves the child sessions' cards", async () => {
    const daemon = install({ view: true });
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvSubagents(SID, true), { wrapper });
    await waitFor(() => expect(result.current.cards).toHaveLength(1));
    await waitFor(() => expect(daemon.calls).toContain(VIEW_URL));
    expect(result.current.cards[0]).toEqual({
      key: "s:child-1",
      name: "Scout",
      toolCalls: 4,
      errors: 1,
      tokens: null,
      files: null,
      open: { kind: "session", sessionId: "child-1" },
    });
    expect(result.current.reader).toBeNull();
  });

  it("a failed card read leaves the sidecar rows' cards", async () => {
    const daemon = install({ card: true });
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvSubagents(SID, true), { wrapper });
    await waitFor(() => expect(result.current.cards).toHaveLength(2));
    await waitFor(() => expect(daemon.calls).toContain(CARD_URL));
    expect(result.current.cards.map((c) => [c.name, c.open.kind])).toEqual([
      ["scout", "sidecar"],
      ["builder", "sidecar"],
    ]);
    expect(result.current.reader).toEqual({ kb: "demo", artifactId: "abc123def456" });
  });

  it("both reads failing is no cards, not an error", async () => {
    const daemon = install({ view: true, card: true });
    const { wrapper } = setup();
    const { result } = renderHook(() => useConvSubagents(SID, true), { wrapper });
    await waitFor(() => expect(daemon.calls).toHaveLength(2));
    expect(result.current.cards).toEqual([]);
    expect(result.current.reader).toBeNull();
  });

  it("asks nothing while disabled or without a session", async () => {
    const daemon = install();
    const { wrapper } = setup();
    const off = renderHook(() => useConvSubagents(SID, false), { wrapper });
    const noSid = renderHook(() => useConvSubagents(undefined, true), { wrapper });
    await new Promise<void>((resolve) => setTimeout(resolve, 20));
    expect(daemon.calls).toEqual([]);
    expect(off.result.current.cards).toEqual([]);
    expect(noSid.result.current.cards).toEqual([]);
  });

  it("is inert without a query client provider", async () => {
    const daemon = install();
    const { result } = renderHook(() => useConvSubagents(SID, true));
    await new Promise<void>((resolve) => setTimeout(resolve, 20));
    expect(daemon.calls).toEqual([]);
    expect(result.current).toEqual({ cards: [], reader: null });
  });
});
