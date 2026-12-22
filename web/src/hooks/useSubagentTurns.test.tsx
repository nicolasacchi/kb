// @vitest-environment jsdom
// SUBAGTURNS - one subagent's turns as server state: the right URL for a sidecar and for a session
// of its own, the key under the conversation key, what a refetch costs, the older window and the
// full turn. The daemon is a fetch stub; every name, id and line is invented.

import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { Turn } from "../api/generated/Turn";
import { mkTurn } from "../terminal/convview/convTurnsFixture.testutil";
import {
  makeDaemon,
  probes,
  stubDaemon,
  transcriptKey,
  turnReads,
  type FakeTranscript,
} from "../terminal/convview/subagentTurnsFixture.testutil";
import { conversationKey } from "./useConversation";
import type { ConvTurnsValue } from "../terminal/convview/mergeTurns";
import { convTurnsKey, OPEN_TURNS } from "./useConvTurns";
import { SIDECAR_TURNS, subagentTurnsKey, useSubagentTurns, type SubagentTurnsValue } from "./useSubagentTurns";

const PARENT = "parent-1";
const CHILD = "child-1";
const AGENT = "agent-a1";

/** A sidecar's stored turns: every one is marked as a sidechain, as the daemon serves them. */
const sidecarTurns = (n: number): Turn[] =>
  Array.from({ length: n }, (_, i) => mkTurn(i, { role: i === 0 ? "human" : "assistant", sidechain: true, agent_id: AGENT }));
const sessionTurns = (n: number): Turn[] => Array.from({ length: n }, (_, i) => mkTurn(i, { role: i % 2 === 0 ? "human" : "assistant" }));

const sidecar = (t: FakeTranscript) => ({ [transcriptKey(PARENT, AGENT)]: t });
const heldTurns = (v: SubagentTurnsValue | undefined): Turn[] => (v?.windows ?? []).flatMap((w) => w.turns);

function setup() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
  return { qc, wrapper };
}

const tick = (): Promise<void> => new Promise<void>((resolve) => setTimeout(resolve, 20));

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("useSubagentTurns", () => {
  it("the key is a child of the conversation key of the session that holds the transcript", () => {
    expect(subagentTurnsKey(PARENT, AGENT, "4.0.300.1")).toEqual([...conversationKey(PARENT), "subagent-turns", AGENT, "4.0.300.1"]);
    expect(subagentTurnsKey(PARENT, AGENT, "4.0.300.1")).toEqual(["sessions", "conversation", PARENT, "subagent-turns", AGENT, "4.0.300.1"]);
    expect(subagentTurnsKey(CHILD, null)).toEqual(["sessions", "conversation", CHILD, "subagent-turns", null, null]);
  });

  it("a session's own turns are never held under a digest", async () => {
    const d = makeDaemon({ [transcriptKey(CHILD)]: { turns: sessionTurns(3) } });
    stubDaemon(d);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useSubagentTurns(CHILD, null, true, "9.9.9.9"), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    expect(qc.getQueryData(subagentTurnsKey(CHILD, null))).toBe(result.current.value);
  });

  it("a sidecar is ONE lean tail read of the parent session, named by agent", async () => {
    const d = makeDaemon(sidecar({ turns: sidecarTurns(5) }));
    stubDaemon(d);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useSubagentTurns(PARENT, AGENT, true), { wrapper });
    expect(result.current.loading).toBe(true);
    await waitFor(() => expect(result.current.value).toBeDefined());
    expect(d.calls).toHaveLength(1);
    const [u] = turnReads(d);
    expect(u.pathname).toBe(`/api/sessions/${PARENT}/view`);
    expect(u.searchParams.get("fields")).toBe("turns,lean");
    expect(u.searchParams.get("agent")).toBe(AGENT);
    expect(u.searchParams.get("turns")).toBe(SIDECAR_TURNS);
    expect(result.current.loading).toBe(false);
    expect(result.current.failed).toBe(false);
    expect(result.current.value).toMatchObject({ found: true, available: true, truncated: false, total: 5 });
    expect(heldTurns(result.current.value).map((t) => t.ordinal)).toEqual([0, 1, 2, 3, 4]);
    expect(qc.getQueryData(subagentTurnsKey(PARENT, AGENT))).toBe(result.current.value);
  });

  it("a sidecar's turns are held as the subagent's own conversation, not as sidechain turns", async () => {
    const d = makeDaemon(sidecar({ turns: sidecarTurns(3) }));
    stubDaemon(d);
    const { wrapper } = setup();
    const { result } = renderHook(() => useSubagentTurns(PARENT, AGENT, true), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    expect(heldTurns(result.current.value).map((t) => t.sidechain)).toEqual([false, false, false]);
    expect(heldTurns(result.current.value).map((t) => t.agent_id)).toEqual([AGENT, AGENT, AGENT]);
  });

  it("a subagent that is a session of its own is read from that session, with no agent", async () => {
    const turns = [...sessionTurns(3), mkTurn(3, { role: "assistant", sidechain: true, agent_id: "nested" })];
    const d = makeDaemon({ [transcriptKey(CHILD)]: { turns } });
    stubDaemon(d);
    const { wrapper } = setup();
    const { result } = renderHook(() => useSubagentTurns(CHILD, null, true), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    expect(d.calls).toHaveLength(1);
    const [u] = turnReads(d);
    expect(u.pathname).toBe(`/api/sessions/${CHILD}/view`);
    expect(u.searchParams.get("fields")).toBe("turns,lean");
    expect(u.searchParams.has("agent")).toBe(false);
    expect(u.searchParams.get("turns")).toBe(String(OPEN_TURNS));
    expect(result.current.value).toMatchObject({ found: true, available: true, truncated: false, total: 4 });
    // Its own nested subagent turns stay marked: the list hides and counts them, as in the main view.
    expect(heldTurns(result.current.value).map((t) => t.sidechain)).toEqual([false, false, false, true]);
  });

  it("passes on what the daemon says about the stored transcript", async () => {
    const d = makeDaemon({
      [transcriptKey(PARENT, "gone")]: { turns: [], available: false },
      [transcriptKey(PARENT, "cut")]: { turns: sidecarTurns(2), truncated: true },
    });
    stubDaemon(d);
    const { wrapper } = setup();
    const gone = renderHook(() => useSubagentTurns(PARENT, "gone", true), { wrapper });
    const cut = renderHook(() => useSubagentTurns(PARENT, "cut", true), { wrapper });
    await waitFor(() => expect(gone.result.current.value).toBeDefined());
    await waitFor(() => expect(cut.result.current.value).toBeDefined());
    expect(gone.result.current.value).toMatchObject({ found: true, available: false, truncated: false, total: 0, windows: [] });
    expect(cut.result.current.value).toMatchObject({ found: true, available: true, truncated: true, total: 2 });
  });

  it("a 404 is a held answer that says not found; another failure is a failed read", async () => {
    const d = makeDaemon({ [transcriptKey(PARENT, "broken")]: { turns: [], status: 500 } });
    stubDaemon(d);
    const { wrapper } = setup();
    const missing = renderHook(() => useSubagentTurns(PARENT, "nobody", true), { wrapper });
    const broken = renderHook(() => useSubagentTurns(PARENT, "broken", true), { wrapper });
    await waitFor(() => expect(missing.result.current.value).toBeDefined());
    await waitFor(() => expect(broken.result.current.failed).toBe(true));
    expect(missing.result.current.value).toMatchObject({ found: false, total: 0, windows: [] });
    expect(missing.result.current.failed).toBe(false);
    expect(broken.result.current.value).toBeUndefined();
    expect(broken.result.current.loading).toBe(false);
  });

  it("an answer that ignored the agent is a failed read, never the session's own turns", async () => {
    // A daemon that predates `agent`: the parent's own turns, with no `subagent` member.
    const body = { grammar: "session-view/1", session_id: PARENT, turns: sessionTurns(4), turns_total: 4, turns_returned: 4 };
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => ({ ok: true, status: 200, json: async () => body })),
    );
    const { wrapper } = setup();
    const { result } = renderHook(() => useSubagentTurns(PARENT, AGENT, true), { wrapper });
    await waitFor(() => expect(result.current.failed).toBe(true));
    expect(result.current.value).toBeUndefined();
  });

  it("asks nothing while disabled or without a session", async () => {
    const d = makeDaemon(sidecar({ turns: sidecarTurns(3) }));
    stubDaemon(d);
    const { wrapper } = setup();
    const off = renderHook(() => useSubagentTurns(PARENT, AGENT, false), { wrapper });
    const noSid = renderHook(() => useSubagentTurns(undefined, AGENT, true), { wrapper });
    await tick();
    expect(d.calls).toEqual([]);
    expect(off.result.current).toMatchObject({ value: undefined, loading: false, failed: false });
    expect(noSid.result.current).toMatchObject({ value: undefined, loading: false, failed: false });
  });

  it("is inert without a query client provider", async () => {
    const d = makeDaemon(sidecar({ turns: sidecarTurns(3) }));
    stubDaemon(d);
    const { result } = renderHook(() => useSubagentTurns(PARENT, AGENT, true));
    await tick();
    expect(d.calls).toEqual([]);
    expect(result.current).toMatchObject({ value: undefined, loading: false, failed: false });
    await act(async () => {
      await result.current.loadOlder();
    });
    expect(d.calls).toEqual([]);
  });

  it("a second observer of the same subagent shares the held turns and asks nothing", async () => {
    const d = makeDaemon(sidecar({ turns: sidecarTurns(3) }));
    stubDaemon(d);
    const { wrapper } = setup();
    const first = renderHook(() => useSubagentTurns(PARENT, AGENT, true), { wrapper });
    await waitFor(() => expect(first.result.current.value).toBeDefined());
    first.unmount();
    const again = renderHook(() => useSubagentTurns(PARENT, AGENT, true), { wrapper });
    await tick();
    expect(again.result.current.value?.total).toBe(3);
    expect(turnReads(d)).toHaveLength(1);
    expect(probes(d)).toHaveLength(0);
  });

  it("a refetch under the parent's conversation key probes the capture first and keeps the held turns when it did not move", async () => {
    const transcript: FakeTranscript = { turns: sidecarTurns(3) };
    const d = makeDaemon(sidecar(transcript), { [PARENT]: "g1" });
    stubDaemon(d);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useSubagentTurns(PARENT, AGENT, true), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    expect(probes(d)).toHaveLength(0);

    // The first refetch has no generation to offer: it learns it, then reads the full tail window.
    await act(async () => {
      await qc.invalidateQueries({ queryKey: conversationKey(PARENT) });
    });
    await waitFor(() => expect(turnReads(d)).toHaveLength(2));
    expect(probes(d)).toHaveLength(1);
    expect(probes(d)[0].pathname).toBe(`/api/sessions/${PARENT}/view`);
    expect(turnReads(d)[1].searchParams.get("turns")).toBe(SIDECAR_TURNS);
    expect(turnReads(d)[1].searchParams.get("agent")).toBe(AGENT);
    await waitFor(() => expect(result.current.value?.captureGen).toBe("g1"));
    // The probe was asked before the turns it is stored with.
    const order = d.calls.map((c) => (c.includes("fields=conversation") ? "probe" : "turns"));
    expect(order).toEqual(["turns", "probe", "turns"]);
    const held = result.current.value;
    const firstTurn = heldTurns(held)[0];

    // The same capture again (any session.state does this): one probe, no turns read, the same value.
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["sessions", "conversation"] });
    });
    await waitFor(() => expect(probes(d)).toHaveLength(2));
    expect(probes(d)[1].searchParams.get("conv_gen")).toBe("g1");
    await tick();
    expect(turnReads(d)).toHaveLength(2);
    expect(result.current.value).toBe(held);

    // The parent is captured again with one more turn: the turns are read again, the old rows keep their identity.
    transcript.turns = [...transcript.turns, mkTurn(3, { role: "assistant", sidechain: true, agent_id: AGENT })];
    d.gens[PARENT] = "g2";
    await act(async () => {
      await qc.invalidateQueries({ queryKey: conversationKey(PARENT) });
    });
    await waitFor(() => expect(result.current.value?.total).toBe(4));
    expect(turnReads(d)).toHaveLength(3);
    expect(result.current.value?.captureGen).toBe("g2");
    expect(heldTurns(result.current.value).map((t) => t.ordinal)).toEqual([0, 1, 2, 3]);
    expect(heldTurns(result.current.value)[0]).toBe(firstTurn);
  });

  it("another session's capture does not touch it", async () => {
    const d = makeDaemon(sidecar({ turns: sidecarTurns(3) }), { [PARENT]: "g1" });
    stubDaemon(d);
    const { qc, wrapper } = setup();
    const { result } = renderHook(() => useSubagentTurns(PARENT, AGENT, true), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    await act(async () => {
      await qc.invalidateQueries({ queryKey: conversationKey("someone-else") });
    });
    await tick();
    expect(d.calls).toHaveLength(1);
  });

  it("a sidecar is held whole after its one read: every turn, nothing older to load", async () => {
    const d = makeDaemon(sidecar({ turns: sidecarTurns(130) }));
    stubDaemon(d);
    const { wrapper } = setup();
    const { result } = renderHook(() => useSubagentTurns(PARENT, AGENT, true), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    expect(heldTurns(result.current.value).map((t) => t.ordinal)).toEqual(Array.from({ length: 130 }, (_, i) => i));
    expect(result.current.value?.total).toBe(130);
    await act(async () => {
      await result.current.loadOlder();
    });
    expect(d.calls).toHaveLength(1);
  });

  it("a changed row digest reads the turns again though the capture generation did not move", async () => {
    const transcript: FakeTranscript = { turns: sidecarTurns(3) };
    const d = makeDaemon(sidecar(transcript), { [PARENT]: "g1" });
    stubDaemon(d);
    const { qc, wrapper } = setup();
    // The session's own turn list is open and names the capture: the first read stores it, no probe.
    qc.setQueryData<ConvTurnsValue>(convTurnsKey(PARENT), { total: 0, captureGen: "g1", windows: [] });
    const { result, rerender } = renderHook(({ digest }: { digest: string }) => useSubagentTurns(PARENT, AGENT, true, digest), {
      wrapper,
      initialProps: { digest: "3.0.300.1" },
    });
    await waitFor(() => expect(result.current.value).toBeDefined());
    expect(result.current.value?.captureGen).toBe("g1");
    expect(d.calls).toHaveLength(1);
    const first = result.current.value;
    const firstTurn = heldTurns(first)[0];

    // Neither signal moved: an invalidation costs one probe and no turns read.
    await act(async () => {
      await qc.invalidateQueries({ queryKey: conversationKey(PARENT) });
    });
    await waitFor(() => expect(probes(d)).toHaveLength(1));
    expect(probes(d)[0].searchParams.get("conv_gen")).toBe("g1");
    await tick();
    expect(turnReads(d)).toHaveLength(1);
    expect(result.current.value).toBe(first);

    // The sidecar was stored anew under the same generation: only its row's figures say so.
    transcript.turns = [...transcript.turns, mkTurn(3, { role: "assistant", sidechain: true, agent_id: AGENT })];
    rerender({ digest: "4.0.450.1" });
    // The turns read with the old figures stay up until the new ones are in.
    expect(result.current.value).toBe(first);
    expect(result.current.loading).toBe(false);
    await waitFor(() => expect(result.current.value?.total).toBe(4));
    expect(turnReads(d)).toHaveLength(2);
    expect(turnReads(d)[1].searchParams.get("agent")).toBe(AGENT);
    expect(probes(d)).toHaveLength(1);
    expect(qc.getQueryData(subagentTurnsKey(PARENT, AGENT, "4.0.450.1"))).toBe(result.current.value);
    // The rows that did not change keep their identity across the two reads.
    expect(heldTurns(result.current.value)[0]).toBe(firstTurn);

    // The same digest again asks nothing.
    rerender({ digest: "4.0.450.1" });
    await tick();
    expect(turnReads(d)).toHaveLength(2);
  });

  it("a card opened after its digest changed reads the turns again, not the ones held under the old figures", async () => {
    const transcript: FakeTranscript = { turns: sidecarTurns(3) };
    const d = makeDaemon(sidecar(transcript));
    stubDaemon(d);
    const { wrapper } = setup();
    const before = renderHook(() => useSubagentTurns(PARENT, AGENT, true, "3.0.300.1"), { wrapper });
    await waitFor(() => expect(before.result.current.value).toBeDefined());
    before.unmount();
    transcript.turns = sidecarTurns(5);
    const after = renderHook(() => useSubagentTurns(PARENT, AGENT, true, "5.0.500.1"), { wrapper });
    expect(after.result.current.value).toBeUndefined();
    await waitFor(() => expect(after.result.current.value?.total).toBe(5));
    expect(turnReads(d)).toHaveLength(2);
  });

  it("a session's turns: loadOlder reads the window below the held one, once, and stops at the first turn", async () => {
    const d = makeDaemon({ [transcriptKey(CHILD)]: { turns: sessionTurns(30) } });
    stubDaemon(d);
    const { wrapper } = setup();
    const { result } = renderHook(() => useSubagentTurns(CHILD, null, true), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    expect(heldTurns(result.current.value).map((t) => t.ordinal)[0]).toBe(30 - OPEN_TURNS);
    expect(result.current.value?.total).toBe(30);

    await act(async () => {
      await Promise.all([result.current.loadOlder(), result.current.loadOlder()]);
    });
    expect(turnReads(d)).toHaveLength(2);
    const older = turnReads(d)[1].searchParams;
    expect(older.get("turns")).toBe(`0..${30 - OPEN_TURNS - 1}`);
    expect(older.get("fields")).toBe("turns,lean");
    expect(older.has("agent")).toBe(false);
    await waitFor(() => expect(heldTurns(result.current.value)).toHaveLength(30));
    expect(result.current.value).toMatchObject({ found: true, available: true, truncated: false, total: 30 });

    await act(async () => {
      await result.current.loadOlder();
    });
    expect(turnReads(d)).toHaveLength(2);
  });

  it("loadFull reads the subagent's own turn in the full shape and swaps it in for the stub", async () => {
    const tool = (result: Record<string, unknown>): Turn =>
      mkTurn(1, {
        role: "assistant",
        sidechain: true,
        agent_id: AGENT,
        items: [{ item: "ToolCall", name: "Read", kind: "file", headline: "a", result, unpaired: false, path_for_link: null } as never],
      });
    const prompt = mkTurn(0, { sidechain: true, agent_id: AGENT });
    const d = makeDaemon(
      sidecar({
        turns: [prompt, tool({ preview: "p", is_error: false, raw: "", raw_truncated: true, raw_bytes: 9 })],
        full: [prompt, tool({ preview: "p", is_error: false, raw: "nine byte" })],
      }),
    );
    stubDaemon(d);
    const { wrapper } = setup();
    const { result } = renderHook(() => useSubagentTurns(PARENT, AGENT, true), { wrapper });
    await waitFor(() => expect(result.current.value).toBeDefined());
    const rawOf = (): string | undefined => {
      const item = heldTurns(result.current.value)[1].items[0];
      return item.item === "ToolCall" ? item.result?.raw : undefined;
    };
    expect(rawOf()).toBe("");
    const promptHeld = heldTurns(result.current.value)[0];

    await act(async () => {
      await Promise.all([result.current.loadFull(1), result.current.loadFull(1)]);
    });
    expect(turnReads(d)).toHaveLength(2);
    const q = turnReads(d)[1].searchParams;
    expect(q.get("fields")).toBe("turns");
    expect(q.get("turns")).toBe("1..1");
    expect(q.get("agent")).toBe(AGENT);
    await waitFor(() => expect(rawOf()).toBe("nine byte"));
    expect(heldTurns(result.current.value)[1].sidechain).toBe(false);
    expect(heldTurns(result.current.value)[0]).toBe(promptHeld);
  });
});
