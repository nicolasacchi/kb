// Pins invariant #23 — the SSE → TanStack Query invalidation MAPPING (the
// bridge itself, not the SSE transport wire format, which #24 covers). The
// `./sse` facade is replaced with an in-memory fake so a test can fire a
// synthetic event of any kind and assert exactly which query-key prefixes
// invalidate — including the v0.24 X3/X4 additions (artifact.excluded/
// included joining the docs-churn gate PLUS the dedicated
// ["exclusions", kb] pane refresh) and the dual-purpose artifact.removed
// (both a docs-churn AND a memories-churn signal). artifact.indexed/
// excluded/included ALSO now double as memories-churn signals: a salience
// PATCH / soft-forget emits no SSE of its own, so the watcher's debounced
// reindex (landing as artifact.indexed, or artifact.excluded/included for
// an exclude toggle) is the only authoritative refresh trigger for the
// ["memories"] query — see queryClient.ts's memoriesGate comment.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type EventCb = (payload: Record<string, unknown>, daemonUrl: string) => void;
const listeners = new Map<string, Set<EventCb>>();
const resyncListeners = new Set<() => void>();
type StatusFn = (s: { daemons: Array<{ phase: string }> }) => void;
const statusListeners = new Set<StatusFn>();
let identityStartedAt = "t0";

vi.mock("./client", async (orig) => ({
  ...(await orig<typeof import("./client")>()),
  fetchIdentity: async () => ({ started_at: identityStartedAt }),
}));

vi.mock("./sse", () => ({
  sse: {
    subscribeEvent: (type: string, fn: EventCb) => {
      let set = listeners.get(type);
      if (!set) {
        set = new Set();
        listeners.set(type, set);
      }
      set.add(fn);
      return () => set!.delete(fn);
    },
    onResync: (fn: () => void) => {
      resyncListeners.add(fn);
      return () => resyncListeners.delete(fn);
    },
    subscribe: (fn: StatusFn) => {
      statusListeners.add(fn);
      fn({ daemons: [{ phase: "idle" }] });
      return () => statusListeners.delete(fn);
    },
  },
}));
function emitStatus(phase: string) {
  statusListeners.forEach((fn) => fn({ daemons: [{ phase }] }));
}

function emit(type: string, payload: Record<string, unknown> = {}) {
  listeners.get(type)?.forEach((fn) => fn(payload, "http://daemon"));
}
function emitGap() {
  resyncListeners.forEach((fn) => fn());
}

import { queryClient, startSseInvalidationBridge } from "./queryClient";

describe("SSE → TanStack invalidation bridge (invariant #23)", () => {
  let spy: ReturnType<typeof vi.spyOn>;
  let teardown: () => void;

  beforeEach(() => {
    spy = vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue(undefined);
    // Fresh bridge (and fresh burst-gate closures) per test, so the first
    // invalidate() of each test is always the gate's synchronous LEADING
    // edge — no fake timers needed to observe it.
    teardown = startSseInvalidationBridge();
  });
  afterEach(() => {
    teardown();
    listeners.clear();
    resyncListeners.clear();
    statusListeners.clear();
    identityStartedAt = "t0";
    spy.mockRestore();
  });

  function keys(): unknown[] {
    return spy.mock.calls.map(
      (call: unknown[]) => (call[0] as { queryKey: unknown[] }).queryKey,
    );
  }

  // The trailing ["memories"] pins the fix for the stale-salience/
  // stale-forget bug: patch_salience/soft-forget emit no SSE of their own,
  // so artifact.indexed landing (from the watcher's debounced reindex) is
  // the only authoritative signal that ["memories"] must refetch.
  it("artifact.indexed burst-invalidates the whole docs-churn key set for its kb, AND the memories gate", () => {
    emit("artifact.indexed", { kb: "demo" });
    expect(keys()).toEqual([
      ["docs", "demo"],
      ["doc", "demo"],
      ["tags", "demo"],
      ["facets", "demo"],
      ["folders", "demo"],
      ["versions", "demo"],
      ["edges", "demo"],
      ["codeRefs", "demo"],
      ["search"],
      ["timeline", "demo"],
      ["memories"],
    ]);
  });

  // invariant:23 — v0.24 X3/X4: exclusion intent kinds ride the SAME docs
  // churn gate AND directly refresh the Settings → Excluded pane's own key.
  // They ALSO ride the memories gate (an excluded/re-included artifact can
  // be a memory), same dual-purpose shape as artifact.removed below.
  it("artifact.excluded ALSO invalidates [\"exclusions\", kb] and the memories gate, beyond the docs churn", () => {
    emit("artifact.excluded", { kb: "demo" });
    expect(keys()).toEqual([
      ["docs", "demo"],
      ["doc", "demo"],
      ["tags", "demo"],
      ["facets", "demo"],
      ["folders", "demo"],
      ["versions", "demo"],
      ["edges", "demo"],
      ["codeRefs", "demo"],
      ["search"],
      ["timeline", "demo"],
      ["exclusions", "demo"],
      ["memories"],
    ]);
  });

  it("artifact.included mirrors artifact.excluded's key set", () => {
    emit("artifact.included", { kb: "demo" });
    expect(keys()).toEqual([
      ["docs", "demo"],
      ["doc", "demo"],
      ["tags", "demo"],
      ["facets", "demo"],
      ["folders", "demo"],
      ["versions", "demo"],
      ["edges", "demo"],
      ["codeRefs", "demo"],
      ["search"],
      ["timeline", "demo"],
      ["exclusions", "demo"],
      ["memories"],
    ]);
  });

  it("comments.updated targets the open document's review + the fleet inbox + resurface + the note browser", () => {
    emit("comments.updated", { kb: "demo", artifact_id: "a1" });
    expect(keys()).toEqual([
      ["review", "demo", "a1"],
      ["inbox"],
      ["resurface", "demo"],
      ["review-notes"],
    ]);
  });

  it("note.* invalidates the shared notes store, no kb scoping", () => {
    for (const t of ["note.created", "note.updated", "note.deleted"]) {
      emit(t, { kb: "demo" });
    }
    expect(keys()).toEqual([["notes"], ["notes"], ["notes"]]);
  });

  it("anchor.added/removed invalidate the daemon-wide corkboard", () => {
    emit("anchor.added", {});
    emit("anchor.removed", {});
    expect(keys()).toEqual([["anchors"], ["anchors"]]);
  });

  it("list.updated invalidates the index plus the targeted list detail", () => {
    emit("list.updated", { kb: "demo", id: "L1" });
    expect(keys()).toEqual([["lists"], ["list", "demo", "L1"]]);
  });

  it("list.entry.added keys its detail off `list_id`, not `id`", () => {
    emit("list.entry.added", { kb: "demo", list_id: "L1" });
    expect(keys()).toEqual([["lists"], ["list", "demo", "L1"]]);
  });

  it("memory.ingested burst-invalidates the memories prefix", () => {
    emit("memory.ingested", {});
    expect(keys()).toEqual([["memories"]]);
  });

  // W3.C-b — session.captured now ALSO refreshes the reflection canvas's
  // `session` lane, from its own one-line subscription (NOT a line inside
  // the memories-gate loop, so a memory.* event doesn't refetch four lanes).
  // A kb-less payload falls back to the un-scoped prefix, like every other
  // handler here.
  it("session.captured rides the memories gate AND refreshes the timeline lanes", () => {
    emit("session.captured", { kb: "demo" });
    expect(keys()).toEqual([
      ["memories"],
      ["timeline", "demo"],
      ["sessions", "card"],
      ["session"],
      ["sessions", "conversation"],
      ["sessions", "files"],
      ["sessions", "commits"],
      ["changes"],
    ]);
  });

  it("session.captured without a kb invalidates the whole timeline prefix", () => {
    emit("session.captured", {});
    expect(keys()).toEqual([
      ["memories"],
      ["timeline"],
      ["sessions", "card"],
      ["session"],
      ["sessions", "conversation"],
      ["sessions", "files"],
      ["sessions", "commits"],
      ["changes"],
    ]);
  });

  // artifact.removed is dual-purpose: a docs-churn signal (row leaves the
  // gallery) AND a memories-churn signal (a forgotten memory is a removed
  // artifact) — both listeners are registered on the one event kind.
  it("artifact.removed fires BOTH the docs churn and the memories gate", () => {
    emit("artifact.removed", { kb: "demo" });
    expect(keys()).toEqual([
      ["docs", "demo"],
      ["doc", "demo"],
      ["tags", "demo"],
      ["facets", "demo"],
      ["folders", "demo"],
      ["versions", "demo"],
      ["edges", "demo"],
      ["codeRefs", "demo"],
      ["search"],
      ["timeline", "demo"],
      ["memories"],
    ]);
  });

  it("history.recorded refreshes reading progress, resurface, lists, the calendar and the timeline", () => {
    emit("history.recorded", { kb: "demo" });
    expect(keys()).toEqual([
      ["readingProgress", "demo"],
      ["resurface", "demo"],
      ["lists"],
      ["list", "demo"],
      ["calendar", "demo"],
      // W3.C-b — the canvas's read + comment lanes read the same history rows.
      ["timeline", "demo"],
    ]);
  });

  // OL IDEA2 — a new OPEN moves read-faceted Library shelves; nothing else.
  it("history.recorded kind=open also invalidates read-faceted docs queries only", () => {
    emit("history.recorded", { kb: "demo", kind: "open" });
    type Call = {
      queryKey: unknown[];
      predicate?: (q: { queryKey: unknown[] }) => boolean;
    };
    const docsCall = (spy.mock.calls as unknown as [Call][])
      .map((c) => c[0])
      .find((c) => c.queryKey[0] === "docs");
    expect(docsCall?.queryKey).toEqual(["docs", "demo"]);
    const pred = docsCall!.predicate!;
    expect(pred({ queryKey: ["docs", "demo", { read: ["changed"] }, 200] })).toBe(true);
    expect(pred({ queryKey: ["docs", "demo", { read: [] }, 200] })).toBe(false);
    expect(pred({ queryKey: ["docs", "demo", { tags: ["x"] }, 200] })).toBe(false);
    expect(pred({ queryKey: ["sinceVisit", "demo", "abc"] })).toBe(false);
    // Non-open history events (search / comment) leave the shelves alone.
    spy.mockClear();
    emit("history.recorded", { kb: "demo", kind: "search" });
    expect(keys().some((k) => (k as unknown[])[0] === "docs")).toBe(false);
  });

  // LSC-4 — session.state fires only on a derived-state TRANSITION (never
  // per beat), so a direct un-gated invalidation of the live-status query
  // is enough — no burst gate, unlike the bursty artifact-churn kinds above.
  // The card stays prefix-wide (a card shows other sessions: its children and
  // its terminal lane); the conversation and the detail bundle read only
  // their own session, so they are scoped to the one the payload names.
  it("session.state invalidates the live-sessions cockpit query, every card, and the named session's conversation and detail", () => {
    emit("session.state", { session_id: "sid-1", kb: "demo" });
    expect(keys()).toEqual([
      ["sessions", "live"],
      ["sessions", "card"],
      ["sessions", "conversation", "sid-1"],
      ["session", "sid-1"],
    ]);
  });

  // A payload that names no session cannot be scoped: it keeps the broad
  // prefixes rather than refreshing nothing.
  it.each([{}, { session_id: "" }, { session_id: 7 }])(
    "session.state without a usable session_id (%j) invalidates the whole prefixes",
    (payload) => {
      emit("session.state", payload);
      expect(keys()).toEqual([
        ["sessions", "live"],
        ["sessions", "card"],
        ["sessions", "conversation"],
        ["session"],
      ]);
    },
  );

  // DISP14 — one arm: the dispatch prefix and the session card (its control lane).
  it("dispatch.updated invalidates [\"dispatch\"] and the session cards, nothing else", () => {
    emit("dispatch.updated", { seq: 3, id: "d-3", kind: "approve", of: "d-1", root: "d-1", state: "queued" });
    expect(keys()).toEqual([["dispatch"], ["sessions", "card"]]);
  });

  // T14 — each term.* lifecycle kind invalidates ["terms"] and nothing
  // under ["sessions"] (the kinds fire only on a CHANGE; no burst gate).
  it.each(["term.created", "term.ended", "term.state"])(
    "%s invalidates exactly [\"terms\"]",
    (kind) => {
      emit(kind, { term: "t1" });
      expect(keys()).toEqual([["terms"]]);
    },
  );

  // CMDSETTINGS — the overlay event invalidates the catalogue query only.
  it("term.commands invalidates exactly [\"term\", \"commands\"]", () => {
    emit("term.commands", { rev: 3 });
    expect(keys()).toEqual([["term", "commands"]]);
  });

  // PQUI — a project's queue event invalidates that project's key only.
  it("term.prompts invalidates exactly [\"term\", \"prompts\", project]", () => {
    emit("term.prompts", { project: "demo", rev: 3 });
    expect(keys()).toEqual([["term", "prompts", "demo"]]);
  });
  it("term.prompts without a project invalidates the prefix, and a rev drop to 0 still reloads", () => {
    emit("term.prompts", { rev: 1 });
    expect(keys()).toEqual([["term", "prompts"]]);
    emit("term.prompts", { project: "demo", rev: 0 });
    expect(keys().at(-1)).toEqual(["term", "prompts", "demo"]);
  });

  // SL4 — the slate bridge. These four cases pin the EXACT key set: a fifth
  // key appearing here (or one of these going missing) is the bug the
  // design's "with the ledger comment and the vitest case that pins the
  // exact key set" line is guarding against.
  it("slate.updated directly invalidates the list and the named slate's board", () => {
    emit("slate.updated", { slug: "kb", seq: 66, kind: "found" });
    expect(keys()).toEqual([["slates"], ["slate", "kb"], ["sessions", "card"], ["session"], ["changes"]]);
  });

  // ["slate", slug, "history"] is a strict EXTENSION of ["slate", slug], so
  // the drawer refreshes on the same one call — asserted here as a key-shape
  // fact so nobody "fixes" it by adding a third invalidation.
  it("the board key is a prefix of the history key, so one invalidation reaches both", () => {
    const board = ["slate", "kb"];
    const history = ["slate", "kb", "history"];
    expect(history.slice(0, board.length)).toEqual(board);
  });

  it("slate.deleted invalidates the list and the purged slate", () => {
    emit("slate.deleted", { slug: "kb" });
    expect(keys()).toEqual([["slates"], ["slate", "kb"], ["changes"]]);
  });

  it("a slate event with no slug falls back to the whole slate prefix", () => {
    emit("slate.updated", {});
    expect(keys()).toEqual([["slates"], ["slate"], ["sessions", "card"], ["session"], ["changes"]]);
  });

  it("slate.updated is NOT burst-gated — two appends invalidate twice", () => {
    emit("slate.updated", { slug: "kb", seq: 1 });
    emit("slate.updated", { slug: "kb", seq: 2 });
    // The slates/slate pair fires on both appends; ["changes"] rides its own
    // burst gate, so only the leading edge shows inside the cooldown.
    expect(keys()).toEqual([
      ["slates"],
      ["slate", "kb"],
      ["sessions", "card"],
      ["session"],
      ["changes"],
      ["slates"],
      ["slate", "kb"],
      ["sessions", "card"],
      ["session"],
    ]);
  });

  // A4 — the session card's own invalidation: a cached
  // ["sessions","card","s1"] becomes invalidated after session.state and
  // after slate.updated. The spy captures the bridge's invalidateQueries
  // queryKey args; TanStack invalidates by PREFIX, so the emitted
  // ["sessions","card"] prefix reaches the sid-scoped key.
  it("a cached session card is invalidated by session.state", () => {
    emit("session.state", { session_id: "s1", kb: "demo" });
    const cardKey = ["sessions", "card", "s1"];
    const hit = keys().some(
      (k) =>
        Array.isArray(k) &&
        k.length <= cardKey.length &&
        k.every((seg, i) => seg === cardKey[i]),
    );
    expect(hit).toBe(true);
  });

  // FUWEBOPEN — the live-only card's exit: the first capture of a session
  // (session.captured carries its id) invalidates exactly that session's
  // card and detail keys, so the page flips to the full card unprompted.
  it("session.captured with a session_id invalidates that session's card and detail", () => {
    emit("session.captured", { kb: "demo", session_id: "s1" });
    expect(keys()).toContainEqual(["sessions", "card", "s1"]);
    expect(keys()).toContainEqual(["session", "s1"]);
    expect(keys()).not.toContainEqual(["sessions", "card"]);
  });

  it("real cache: a seeded live-only card is invalidated by session.captured", () => {
    spy.mockRestore();
    queryClient.setQueryData(["sessions", "card", "s1"], { capture_pending: true });
    queryClient.setQueryData(["sessions", "card", "other"], { capture_pending: true });
    emit("session.captured", { kb: "demo", session_id: "s1" });
    expect(queryClient.getQueryState(["sessions", "card", "s1"])?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(["sessions", "card", "other"])?.isInvalidated).toBe(false);
    queryClient.removeQueries({ queryKey: ["sessions", "card"] });
  });

  // CONVRAIL — the Conversation rail's projection.
  it("session.state with a session_id invalidates only that session's conversation key", () => {
    emit("session.state", { session_id: "s1", kb: "demo" });
    expect(keys()).toContainEqual(["sessions", "conversation", "s1"]);
    expect(keys()).not.toContainEqual(["sessions", "conversation"]);
  });

  it("session.captured with a session_id invalidates only that session's conversation key", () => {
    emit("session.captured", { kb: "demo", session_id: "s1" });
    expect(keys()).toContainEqual(["sessions", "conversation", "s1"]);
    expect(keys()).not.toContainEqual(["sessions", "conversation"]);
  });

  it("real cache: session.captured leaves another session's conversation entry valid", () => {
    spy.mockRestore();
    queryClient.setQueryData(["sessions", "conversation", "s1"], { kind: "none" });
    queryClient.setQueryData(["sessions", "conversation", "other"], { kind: "none" });
    emit("session.captured", { kb: "demo", session_id: "s1" });
    expect(queryClient.getQueryState(["sessions", "conversation", "s1"])?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(["sessions", "conversation", "other"])?.isInvalidated).toBe(false);
    queryClient.removeQueries({ queryKey: ["sessions", "conversation"] });
  });

  // CVREFS — the Conversation view's file and commit link lists follow
  // session.captured (scoped to the sid), never session.state.
  it("session.captured with a session_id invalidates that session's files and commits keys", () => {
    emit("session.captured", { kb: "demo", session_id: "s1" });
    expect(keys()).toContainEqual(["sessions", "files", "s1"]);
    expect(keys()).toContainEqual(["sessions", "commits", "s1"]);
    expect(keys()).not.toContainEqual(["sessions", "files"]);
    expect(keys()).not.toContainEqual(["sessions", "commits"]);
  });

  it("real cache: session.captured leaves another session's files and commits entries valid", () => {
    spy.mockRestore();
    for (const sid of ["s1", "other"]) {
      queryClient.setQueryData(["sessions", "files", sid], []);
      queryClient.setQueryData(["sessions", "commits", sid], []);
    }
    emit("session.captured", { kb: "demo", session_id: "s1" });
    expect(queryClient.getQueryState(["sessions", "files", "s1"])?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(["sessions", "commits", "s1"])?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(["sessions", "files", "other"])?.isInvalidated).toBe(false);
    expect(queryClient.getQueryState(["sessions", "commits", "other"])?.isInvalidated).toBe(false);
    queryClient.removeQueries({ queryKey: ["sessions", "files"] });
    queryClient.removeQueries({ queryKey: ["sessions", "commits"] });
  });

  it("session.state does not invalidate the files or commits keys", () => {
    emit("session.state", { session_id: "s1", kb: "demo" });
    const hit = keys().some((k) => Array.isArray(k) && (k[1] === "files" || k[1] === "commits"));
    expect(hit).toBe(false);
  });

  it("a cached session card is invalidated by slate.updated", () => {
    emit("slate.updated", { slug: "kb", seq: 7 });
    const cardKey = ["sessions", "card", "s1"];
    const hit = keys().some(
      (k) =>
        Array.isArray(k) &&
        k.length <= cardKey.length &&
        k.every((seg, i) => seg === cardKey[i]),
    );
    expect(hit).toBe(true);
  });

  // OL IDEA5 — the "since you left" strip's ["changes", since] entries.
  it("session.captured, slate.updated and slate.deleted invalidate [\"changes\"]", () => {
    for (const type of ["session.captured", "slate.updated", "slate.deleted"]) {
      spy.mockClear();
      teardown();
      teardown = startSseInvalidationBridge();
      emit(type, { kb: "demo", slug: "kb" });
      expect(keys(), type).toContainEqual(["changes"]);
    }
  });

  it("a gap/resync invalidates the whole cache with no key filter", () => {
    emitGap();
    expect(spy).toHaveBeenCalledTimes(3);
    expect(spy).toHaveBeenNthCalledWith(1);
  });

  // DISPCLEAN — the board must not wait for the next dispatch.updated after
  // a daemon change.
  it("a gap/resync also names the dispatch board and the session cards", () => {
    emitGap();
    expect(
      spy.mock.calls
        .slice(1)
        .map((c: unknown[]) => (c[0] as { queryKey: unknown[] }).queryKey),
    ).toEqual([["dispatch"], ["sessions", "card"]]);
  });

  it("a disconnected -> connected flip invalidates dispatch and cards", () => {
    emitStatus("disconnected");
    expect(spy).not.toHaveBeenCalled();
    emitStatus("idle");
    expect(keys()).toEqual([["dispatch"], ["sessions", "card"]]);
  });

  it("a steady connected status does not invalidate", () => {
    emitStatus("idle");
    emitStatus("indexing");
    expect(spy).not.toHaveBeenCalled();
  });

  const worldCalls = () => spy.mock.calls.filter((c: unknown[]) => c.length === 0).length;
  const settle = () => new Promise((r) => setTimeout(r, 10));

  it("a changed daemon started_at at a later flip invalidates everything", async () => {
    // First flip: no baseline yet, it takes one and keeps the cache.
    emitStatus("disconnected");
    emitStatus("idle");
    await settle();
    expect(worldCalls()).toBe(0);
    // The daemon restarted: a new started_at at the next flip.
    identityStartedAt = "t1";
    emitStatus("disconnected");
    emitStatus("idle");
    await vi.waitFor(() => expect(worldCalls()).toBe(1));
  });

  it("an unchanged daemon started_at at a later flip keeps the world cache", async () => {
    emitStatus("disconnected");
    emitStatus("idle");
    await settle();
    emitStatus("disconnected");
    emitStatus("idle");
    await settle();
    expect(worldCalls()).toBe(0);
  });

  // FXA4 — real-client pins (brief §7): seed the actual cache and observe
  // isInvalidated, instead of re-implementing prefix matching against spy
  // args. A bridge change to a wrong sibling key or exact-match would fail
  // these while the spy cases above could still pass.
  it("real cache: a seeded ['sessions','card','s1'] is invalidated by session.state", () => {
    spy.mockRestore();
    queryClient.setQueryData(["sessions", "card", "s1"], { schema: "kb-session-card/1" });
    expect(queryClient.getQueryState(["sessions", "card", "s1"])?.isInvalidated).toBe(false);
    emit("session.state", { session_id: "s1", kb: "demo" });
    expect(queryClient.getQueryState(["sessions", "card", "s1"])?.isInvalidated).toBe(true);
    queryClient.removeQueries({ queryKey: ["sessions", "card", "s1"] });
  });

  it("real cache: a seeded ['sessions','card','s1'] is invalidated by slate.updated", () => {
    spy.mockRestore();
    queryClient.setQueryData(["sessions", "card", "s1"], { schema: "kb-session-card/1" });
    emit("slate.updated", { slug: "kb", seq: 7 });
    expect(queryClient.getQueryState(["sessions", "card", "s1"])?.isInvalidated).toBe(true);
    queryClient.removeQueries({ queryKey: ["sessions", "card", "s1"] });
  });

  it("real cache: a seeded ['session','s1'] detail is invalidated by session.state and slate.updated", () => {
    spy.mockRestore();
    queryClient.setQueryData(["session", "s1"], { detail: null });
    emit("session.state", { session_id: "s1", kb: "demo" });
    expect(queryClient.getQueryState(["session", "s1"])?.isInvalidated).toBe(true);
    queryClient.invalidateQueries({ queryKey: ["session", "s1"] });
    // invalidation is sticky; re-seed to confirm slate.updated independently
    queryClient.removeQueries({ queryKey: ["session", "s1"] });
    queryClient.setQueryData(["session", "s1"], { detail: null });
    emit("slate.updated", { slug: "kb", seq: 8 });
    expect(queryClient.getQueryState(["session", "s1"])?.isInvalidated).toBe(true);
    queryClient.removeQueries({ queryKey: ["session", "s1"] });
  });

  const PER_SESSION = [
    ["sessions", "card"],
    ["sessions", "conversation"],
    ["session"],
  ] as const;
  function seedTwoSessions() {
    for (const prefix of PER_SESSION) {
      for (const sid of ["s1", "other"]) queryClient.setQueryData([...prefix, sid], { seeded: true });
    }
    queryClient.setQueryData(["sessions", "live"], []);
  }
  function dropSeeds() {
    for (const prefix of PER_SESSION) queryClient.removeQueries({ queryKey: prefix });
    queryClient.removeQueries({ queryKey: ["sessions", "live"] });
  }

  it("real cache: session.state for one session invalidates every card, and only that session's conversation and detail", () => {
    spy.mockRestore();
    seedTwoSessions();
    emit("session.state", { session_id: "s1", kb: "demo" });
    for (const prefix of PER_SESSION) {
      expect(queryClient.getQueryState([...prefix, "s1"])?.isInvalidated).toBe(true);
    }
    // Another session's card refetches too: it may list s1 as a child, or share its terminal.
    expect(queryClient.getQueryState(["sessions", "card", "other"])?.isInvalidated).toBe(true);
    // Its conversation and its ten-request detail bundle read only their own session: left alone.
    expect(queryClient.getQueryState(["sessions", "conversation", "other"])?.isInvalidated).toBe(false);
    expect(queryClient.getQueryState(["session", "other"])?.isInvalidated).toBe(false);
    // The live-status list is one shared read: every flip still refreshes it.
    expect(queryClient.getQueryState(["sessions", "live"])?.isInvalidated).toBe(true);
    dropSeeds();
  });

  it("real cache: a child's session.state reaches its parent's card and the parent's paged children", () => {
    spy.mockRestore();
    queryClient.setQueryData(["sessions", "card", "parent"], { schema: "kb-session-card/1" });
    queryClient.setQueryData(["sessions", "card", "parent", "children", "2::c1"], { pages: [] });
    emit("session.state", { session_id: "child-1", kb: "demo" });
    expect(queryClient.getQueryState(["sessions", "card", "parent"])?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(["sessions", "card", "parent", "children", "2::c1"])?.isInvalidated).toBe(true);
    queryClient.removeQueries({ queryKey: ["sessions", "card"] });
  });

  it("real cache: session.state without a session id still invalidates every session's reads", () => {
    spy.mockRestore();
    seedTwoSessions();
    emit("session.state", {});
    for (const prefix of PER_SESSION) {
      for (const sid of ["s1", "other"]) {
        expect(queryClient.getQueryState([...prefix, sid])?.isInvalidated).toBe(true);
      }
    }
    dropSeeds();
  });
});
