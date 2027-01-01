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
//
// The first describe spies on the calls the bridge makes. The later ones run
// the real cache: which entries an event reaches is decided by predicates, so
// only the cache can say what was left alone, and what a hidden tab fetched.
import { focusManager, QueryObserver } from "@tanstack/react-query";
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

const daemon = vi.hoisted(() => ({ identity: { terminal: { files: { kb: "files" } } } as unknown }));
vi.mock("../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../hooks/useArtifactHost")>()),
  knownIdentity: () => daemon.identity,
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

  // Two entries appear twice: every ["versions"] entry is marked and the
  // changed artifact's refetched; the ["docs"] folder listings and the paged
  // row sets go through separate gates.
  const CHURN = [
    ["doc", "demo"],
    ["tags", "demo"],
    ["facets", "demo"],
    ["folders", "demo"],
    ["versions", "demo"],
    ["versions", "demo"],
    ["edges", "demo"],
    ["codeRefs", "demo"],
    ["search"],
    ["timeline", "demo"],
    ["docs", "demo"],
    ["docs", "demo"],
  ];

  // The trailing ["memories"] pins the fix for the stale-salience/
  // stale-forget bug: patch_salience/soft-forget emit no SSE of their own,
  // so artifact.indexed landing (from the watcher's debounced reindex) is
  // the only authoritative signal that ["memories"] must refetch.
  it("artifact.indexed burst-invalidates the whole docs-churn key set for its kb, AND the memories gate", () => {
    emit("artifact.indexed", { kb: "demo" });
    expect(keys()).toEqual([...CHURN, ["memories"], ["sessions", "knowledge", "memories"]]);
  });

  // invariant:23 — v0.24 X3/X4: exclusion intent kinds ride the SAME docs
  // churn gate AND directly refresh the Settings → Excluded pane's own key.
  // They ALSO ride the memories gate (an excluded/re-included artifact can
  // be a memory), same dual-purpose shape as artifact.removed below.
  it("artifact.excluded ALSO invalidates [\"exclusions\", kb] and the memories gate, beyond the docs churn", () => {
    emit("artifact.excluded", { kb: "demo" });
    expect(keys()).toEqual([...CHURN, ["exclusions", "demo"], ["memories"]]);
  });

  it("artifact.included mirrors artifact.excluded's key set", () => {
    emit("artifact.included", { kb: "demo" });
    expect(keys()).toEqual([...CHURN, ["exclusions", "demo"], ["memories"]]);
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

  it.each(["ebook.sent", "ebook.failed"])("%s refreshes the sent books and an open ebook dialog", (t) => {
    emit(t, { key: "6f1c1f0e", title: "Il faro di Elmer" });
    expect(keys()).toEqual([["ebooks"], ["ebook"]]);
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

  // The ["memories"] call here carries a predicate (the session lens only);
  // the bare ["sessions"] one marks entries stale without fetching. Both are
  // pinned against the real cache below. A kb-less payload falls back to the
  // un-scoped timeline prefix, like every other handler here.
  const CAPTURE = [
    ["memories"],
    ["sessions", "card"],
    ["session"],
    ["sessions", "conversation"],
    ["sessions", "files"],
    ["sessions", "commits"],
    ["term", "pulls"],
    ["sessions"],
    ["session-folders"],
    ["artifact-sessions"],
    ["why"],
    ["changes"],
  ];
  it("session.captured refreshes the timeline lanes, its session's reads and the capture aggregates", () => {
    emit("session.captured", { kb: "demo" });
    expect(keys()).toEqual([["timeline", "demo"], ...CAPTURE]);
  });

  it("session.captured without a kb invalidates the whole timeline prefix", () => {
    emit("session.captured", {});
    expect(keys()).toEqual([["timeline"], ...CAPTURE]);
  });

  // artifact.removed is dual-purpose: a docs-churn signal (row leaves the
  // gallery) AND a memories-churn signal (a forgotten memory is a removed
  // artifact) — both listeners are registered on the one event kind.
  // A removed document leaves the list of what its session wrote, too.
  it("artifact.removed fires BOTH the docs churn and the memories gate", () => {
    emit("artifact.removed", { kb: "demo" });
    expect(keys()).toEqual([...CHURN, ["memories"], ["sessions", "knowledge", "memories"]]);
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
    emit("history.recorded", { kb: "demo", kind: "open", id: 7 });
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

  it("a page turn or a mark (an open without an id) refreshes every Library row set", () => {
    emit("history.recorded", { kb: "demo", kind: "open", artifact_id: "a1" });
    const docs = (
      spy.mock.calls as unknown as [
        { queryKey: unknown[]; predicate?: (q: { queryKey: unknown[] }) => boolean },
      ][]
    )
      .map((c) => c[0])
      .filter((c) => c.queryKey[0] === "docs");
    expect(docs).toHaveLength(1);
    expect(docs[0].predicate!({ queryKey: ["docs", "demo", { tags: ["x"] }, 200] })).toBe(true);
    // The folder listings carry no reading state.
    expect(docs[0].predicate!({ queryKey: ["docs", "demo", "siblings", "pm"] })).toBe(false);
    expect(keys()).toEqual(
      expect.arrayContaining([["readingProgress", "demo"], ["lists"], ["list", "demo"]]),
    );
  });

  // LSC-4 — session.state fires only on a derived-state TRANSITION (never
  // per beat), so a direct un-gated invalidation of the live-status query
  // is enough — no burst gate, unlike the bursty artifact-churn kinds above.
  it("session.state directly invalidates the live-sessions cockpit query", () => {
    emit("session.state", { session_id: "sid-1", kb: "demo" });
    expect(keys()).toEqual([["sessions", "live"], ["sessions", "card"], ["session"]]);
  });

  // DISP14 — one arm: the dispatch prefix and the session card (its control lane).
  it("dispatch.updated invalidates [\"dispatch\"] and the session cards, nothing else", () => {
    emit("dispatch.updated", { seq: 3, id: "d-3", kind: "approve", of: "d-1", root: "d-1", state: "queued" });
    expect(keys()).toEqual([["dispatch"], ["sessions", "card"]]);
  });

  // GSPA1 - one arm: the Guests board's overview prefix and nothing else. The activity feed lives under
  // ["guestlog"] on purpose, so no event ever refetches a page the operator is reading.
  it("guest.updated invalidates [\"guest\"] and nothing else", () => {
    emit("guest.updated", { seq: 9, kind: "paused", grant: "abcd1234" });
    expect(keys()).toEqual([["guest"]]);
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

  // BPH-S3 - pause to free memory: term.pause re-lists the rows and the memory facts, term.memory the facts alone.
  it("term.pause invalidates [\"terms\"] and [\"term\", \"memory\"] and nothing else", () => {
    emit("term.pause", { id: "t1", phase: "planned" });
    expect(keys()).toEqual([["terms"], ["term", "memory"]]);
  });
  it("term.memory invalidates exactly [\"term\", \"memory\"]", () => {
    emit("term.memory", { state: "tight", mode: "on" });
    expect(keys()).toEqual([["term", "memory"]]);
  });

  it("session.named reaches every read that shows a name, and one session's own detail only", () => {
    spy.mockRestore();
    const shows = [["sessions", "live"], ["sessions", "list"], ["sessions", "card", "parent"], ["changes", 1], ["group-sessions", "g1", null], ["terms"], ["session", "s1"], ["term", "starts"], ["term", "who-used", "day", null], ["term-launch-sessions"], ["search-wide", "conversations", "x"], ["memories", "recalled-by", "k", "m"], ["echoes", "k"], ["slate", "alpha"], ["sessions", "conversation", "s1"]];
    for (const key of [...shows, ["session", "s2"]]) queryClient.setQueryData(key, []);
    emit("session.named", { session_id: "s1" });
    const again = (key: unknown[]): boolean | undefined => queryClient.getQueryState(key)?.isInvalidated;
    expect(shows.filter((key) => !again(key))).toEqual([]);
    expect(again(["session", "s2"])).toBe(false);
    queryClient.clear();
  });

  it("groups.changed invalidates [\"groups\"] and the terminals, whose rows say their group", () => {
    emit("groups.changed", { rev: 4 });
    expect(keys()).toEqual([["groups"], ["terms"]]);
  });

  it("term.order reads the terminals only: the order is in their rows", () => {
    emit("term.order", { rev: 2 });
    expect(keys()).toEqual([["terms"]]);
  });

  it("session.link reads what shows a link, and moves no row of a named group", () => {
    emit("session.link", { rev: 4 });
    expect(keys()).toEqual([["terms"], ["sessions", "card"], ["sessions", "conversation"], ["changes"]]);
  });

  // CMDSETTINGS — the overlay event invalidates the catalogue query only.
  it("term.commands invalidates exactly [\"term\", \"commands\"]", () => {
    emit("term.commands", { rev: 3 });
    expect(keys()).toEqual([["term", "commands"]]);
  });

  it("ideas.changed invalidates exactly [\"ideas\"]", () => {
    emit("ideas.changed", { rev: 3 });
    expect(keys()).toEqual([["ideas"]]);
  });

  it("term.launches invalidates exactly [\"term\", \"launches\"]", () => {
    emit("term.launches", { rev: 3 });
    expect(keys()).toEqual([["term", "launches"]]);
  });

  it("term.looked reads the list again, except where this page wrote it", () => {
    emit("term.looked", { rev: 3 });
    expect(keys()).toEqual([["term", "looked"]]);
    queryClient.setQueryData(["term", "looked"], { rev: 4, looks: [] });
    emit("term.looked", { rev: 4 });
    expect(keys()).toEqual([["term", "looked"]]);
    queryClient.removeQueries({ queryKey: ["term", "looked"] });
  });

  it("term.quiet reads the push devices again, with the quiet hours in them", () => {
    emit("term.quiet", { rev: 3 });
    expect(keys()).toEqual([["term", "push"]]);
  });

  // PQUI — a project's queue event invalidates that project's queue only, and the marked messages of all of them.
  it("term.prompts invalidates exactly [\"term\", \"prompts\", project] and the marked messages", () => {
    emit("term.prompts", { project: "demo", rev: 3 });
    expect(keys()).toEqual([
      ["term", "prompts", "demo"],
      ["term", "when-done"],
    ]);
  });
  it("term.prompts without a project invalidates the prefix, and a rev drop to 0 still reloads", () => {
    emit("term.prompts", { rev: 1 });
    expect(keys()).toEqual([
      ["term", "prompts"],
      ["term", "when-done"],
    ]);
    emit("term.prompts", { project: "demo", rev: 0 });
    expect(keys().at(-2)).toEqual(["term", "prompts", "demo"]);
  });

  // SL4 — the slate bridge. These four cases pin the EXACT key set: a fifth
  // key appearing here (or one of these going missing) is the bug the
  // design's "with the ledger comment and the vitest case that pins the
  // exact key set" line is guarding against.
  it("slate.updated directly invalidates the list and the named slate's board", () => {
    emit("slate.updated", { slug: "kb", seq: 66, kind: "found" });
    expect(keys()).toEqual([["slates"], ["slate", "kb"], ["sessions", "card"], ["changes"]]);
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
    expect(keys()).toEqual([["slates"], ["slate"], ["sessions", "card"], ["changes"]]);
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
      ["changes"],
      ["slates"],
      ["slate", "kb"],
      ["sessions", "card"],
    ]);
  });

  // FUWEBOPEN — the live-only card's exit: the first capture of a session
  // (session.captured carries its id) invalidates exactly that session's
  // card, so the page flips to the full card unprompted.
  it("real cache: a seeded live-only card is invalidated by session.captured", () => {
    spy.mockRestore();
    queryClient.setQueryData(["sessions", "card", "s1"], { capture_pending: true });
    queryClient.setQueryData(["sessions", "card", "other"], { capture_pending: true });
    emit("session.captured", { kb: "demo", session_id: "s1" });
    expect(queryClient.getQueryState(["sessions", "card", "s1"])?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(["sessions", "card", "other"])?.isInvalidated).toBe(false);
    queryClient.removeQueries({ queryKey: ["sessions", "card"] });
  });

  // The Worklog keeps its answers under the same prefix as the strip.
  it.each(["session.captured", "slate.updated"])("real cache: %s reaches a day that is held", (t) => {
    spy.mockRestore();
    const day = ["changes", "day", 100, 86_500, null];
    queryClient.setQueryData(day, { projects: [] });
    emit(t, { kb: "demo", session_id: "s1", slug: "kb" });
    expect(queryClient.getQueryState(day)?.isInvalidated).toBe(true);
    queryClient.removeQueries({ queryKey: ["changes"] });
  });

  // CONVRAIL — the Conversation rail's projection is built from the capture: a
  // live-state change cannot move it.
  it("session.state does not invalidate the conversation projection", () => {
    emit("session.state", { session_id: "s1", kb: "demo" });
    expect(keys().some((k) => (k as unknown[])[1] === "conversation")).toBe(false);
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
    expect(spy).toHaveBeenNthCalledWith(1, {});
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

  const worldCalls = () =>
    spy.mock.calls.filter((c: unknown[]) => Object.keys((c[0] ?? {}) as object).length === 0).length;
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

  it("real cache: the terminals list takes the question and the state from session.state, without a request", () => {
    const rows = [
      { id: "a", session_id: "s1", blocked: true, state: "working" },
      { id: "b", session_id: "s2", blocked: true, state: "working" },
    ];
    queryClient.setQueryData(["terms"], rows);
    const blocked = (): unknown[] => (queryClient.getQueryData<typeof rows>(["terms"]) ?? []).map((r) => [r.blocked, r.state]);
    emit("session.state", { session_id: "s1", state: "waiting", blocked: false });
    expect(blocked()).toEqual([[false, "waiting"], [true, "working"]]);
    expect(queryClient.getQueryData<typeof rows>(["terms"])?.[1]).toBe(rows[1]);
    // An event that says neither, or of a session without a terminal, changes nothing.
    const held = queryClient.getQueryData(["terms"]);
    emit("session.state", { session_id: "s1" });
    emit("session.state", { session_id: "s9", blocked: true });
    expect(queryClient.getQueryData(["terms"])).toBe(held);
    expect(keys()).not.toContainEqual(["terms"]);
    queryClient.removeQueries({ queryKey: ["terms"] });
  });

  it("real cache: a seeded ['session','s1'] detail is invalidated by session.state", () => {
    spy.mockRestore();
    queryClient.setQueryData(["session", "s1"], { detail: null });
    emit("session.state", { session_id: "s1", kb: "demo" });
    expect(queryClient.getQueryState(["session", "s1"])?.isInvalidated).toBe(true);
    queryClient.removeQueries({ queryKey: ["session", "s1"] });
  });
});

/// Run what is already due: the clock stands still, every settled fetch lands.
const settle = () => vi.advanceTimersByTimeAsync(0);

/// Put entries in the cache; an entry given no data gets an empty object.
function seed(...entries: Array<{ key: unknown[]; data?: unknown }>) {
  for (const e of entries) queryClient.setQueryData(e.key, e.data ?? {});
}
const at = (...key: unknown[]) => ({ key });

/// The seeded entries an event reached, as JSON keys, sorted.
function stale(): string[] {
  return queryClient
    .getQueryCache()
    .getAll()
    .filter((q) => q.state.isInvalidated)
    .map((q) => JSON.stringify(q.queryKey))
    .sort();
}
const json = (...keys: unknown[][]) => keys.map((k) => JSON.stringify(k)).sort();

/// A mounted reader of an entry already in the cache: mounting fetches nothing,
/// so every call of the returned mock is a refetch.
function mounted(queryKey: unknown[], data: unknown = {}) {
  queryClient.setQueryData(queryKey, data);
  const queryFn = vi.fn(async (): Promise<unknown> => data);
  const unmount = new QueryObserver(queryClient, { queryKey, queryFn }).subscribe(() => {});
  unmounts.push(unmount);
  return queryFn;
}
const unmounts: Array<() => void> = [];

/// The clock is faked throughout: a burst gate outlives its bridge, and a real
/// trailing call would land in a later test.
function realBridge() {
  let teardown: () => void;
  beforeEach(() => {
    vi.useFakeTimers();
    teardown = startSseInvalidationBridge();
  });
  afterEach(() => {
    teardown();
    vi.clearAllTimers();
    vi.useRealTimers();
    for (const off of unmounts.splice(0)) off();
    queryClient.clear();
    focusManager.setFocused(undefined);
    listeners.clear();
    resyncListeners.clear();
    statusListeners.clear();
    identityStartedAt = "t0";
  });
}

describe("what one session event reaches", () => {
  realBridge();

  const perSession = (sid: string) => [
    ["sessions", "card", sid],
    ["sessions", "card", sid, "children", "0::"],
    ["session", sid],
    ["session", sid, "head"],
    ["sessions", "conversation", sid],
    ["sessions", "conversation", sid, "turns"],
    ["sessions", "files", sid],
    ["sessions", "commits", sid],
  ];

  it("a state change reaches the live list and that session's card and detail, no other session's", () => {
    seed(...[...perSession("a"), ...perSession("b"), ["sessions", "live"], ["sessions", "list"]].map((k) => at(...k)));
    emit("session.state", { session_id: "b", state: "waiting" });
    expect(stale()).toEqual(
      json(
        ["sessions", "live"],
        ["sessions", "card", "b"],
        ["sessions", "card", "b", "children", "0::"],
        ["session", "b"],
        ["session", "b", "head"],
      ),
    );
  });

  it("a state change without a session id reaches every session", () => {
    seed(at("sessions", "card", "a"), at("session", "b"));
    emit("session.state", {});
    expect(stale()).toEqual(json(["sessions", "card", "a"], ["session", "b"]));
  });

  // Silence, a reading and a comment move lanes of a session that has no event
  // of its own any more: a minute later any session's event takes it along.
  it("a state change takes along the cards and details read over a minute ago", () => {
    seed(at("sessions", "card", "old"), at("session", "old"), at("sessions", "conversation", "old"));
    vi.setSystemTime(Date.now() + 60_000);
    seed(at("sessions", "card", "new"), at("session", "new"));
    emit("session.state", { session_id: "b" });
    expect(stale()).toEqual(json(["sessions", "card", "old"], ["session", "old"]));
  });

  // The ledger is written after session.captured went out, so what that event
  // refetched may have missed it.
  it("the recall ledger of a capture reaches that session's own recall lanes", () => {
    const lanes = (sid: string) => [
      ["sessions", "card", sid],
      ["session", sid],
      ["sessions", "knowledge", "recalls", sid],
    ];
    seed(...[...lanes("a"), ...lanes("b")].map((k) => at(...k)));
    emit("session.memory_recalls", { kb: "transcripts", session_id: "b", count: 0 });
    expect(stale()).toEqual([]);
    emit("session.memory_recalls", { kb: "transcripts", session_id: "b", count: 2 });
    expect(stale()).toEqual(json(...lanes("b")));
  });

  it("the state of a root session reaches the card of a session running in its terminal", () => {
    seed(
      { key: ["sessions", "card", "child"], data: { summary: { root_session_id: "root" } } },
      { key: ["sessions", "card", "stranger"], data: { summary: { root_session_id: "else" } } },
    );
    emit("session.state", { session_id: "root" });
    expect(stale()).toEqual(json(["sessions", "card", "child"]));
  });

  it("a capture reaches its session's reads and leaves a sibling session alone", () => {
    seed(...[...perSession("a"), ...perSession("b")].map((k) => at(...k)));
    emit("session.captured", { kb: "transcripts", artifact_id: "art-b", session_id: "b" });
    expect(stale()).toEqual(json(...perSession("b")));
  });

  // A long session is captured in parts: the hooks beat under the bare id, a
  // capture names the part, a page may show either.
  it("a part of a long session counts as the session, both ways", () => {
    seed(at("sessions", "conversation", "a"), at("sessions", "card", "a-p02"), at("sessions", "conversation", "ab"));
    emit("session.captured", { kb: "transcripts", artifact_id: "x", session_id: "a-p03" });
    expect(stale()).toEqual(json(["sessions", "conversation", "a"], ["sessions", "card", "a-p02"]));
  });

  it("a capture reaches the cards of the parent, the root and the continued session it names", () => {
    seed(...["parent", "root", "before", "other"].map((s) => at("sessions", "card", s)));
    emit("session.captured", {
      kb: "transcripts",
      artifact_id: "x",
      session_id: "new",
      parent_session_id: "parent",
      root_session_id: "root",
      continued_from_session_id: "before",
    });
    expect(stale()).toEqual(
      json(["sessions", "card", "parent"], ["sessions", "card", "root"], ["sessions", "card", "before"]),
    );
  });

  it("a capture marks the at-rest reads of its session and fetches none of them", async () => {
    const replay = mounted(["sessions", "replay", "b", ""]);
    const images = mounted(["sessions", "images", "b"]);
    const knowledge = mounted(["sessions", "knowledge", "recalls", "b"]);
    seed(
      at("sessions", "outline", "b"),
      at("sessions", "outline", "a"),
      at("sessions", "by-artifact", "transcripts", "x"),
      at("sessions", "by-artifact", "notes", "x"),
      at("sessions", "live"),
      at("sessions", "presence"),
    );
    emit("session.captured", { kb: "transcripts", artifact_id: "x", session_id: "b" });
    await settle();
    for (const read of [replay, images, knowledge]) expect(read).not.toHaveBeenCalled();
    expect(stale()).toEqual(
      json(
        ["sessions", "replay", "b", ""],
        ["sessions", "images", "b"],
        ["sessions", "knowledge", "recalls", "b"],
        ["sessions", "outline", "b"],
        ["sessions", "by-artifact", "transcripts", "x"],
      ),
    );
  });

  it("twenty captures inside one window refetch each aggregate twice", async () => {
    const folders = mounted(["session-folders"]);
    const why = mounted(["why", "notes", "a.html"]);
    for (let i = 0; i < 20; i++) {
      emit("session.captured", { kb: "transcripts", artifact_id: `x${i}`, session_id: `s${i}` });
    }
    await vi.advanceTimersByTimeAsync(5_000);
    expect(folders).toHaveBeenCalledTimes(2);
    expect(why).toHaveBeenCalledTimes(2);
  });

  it("a deleted capture marks every session read but the two with their own poll", () => {
    seed(at("sessions", "list"), at("sessions", "card", "a"), at("sessions", "live"), at("sessions", "presence"));
    emit("session.deleted", { kb: "transcripts", artifact_id: "x" });
    expect(stale()).toEqual(json(["sessions", "list"], ["sessions", "card", "a"]));
  });

  it("a slate append reaches the cards on that slate and no detail", () => {
    seed(
      { key: ["sessions", "card", "on"], data: { slate: { available: true, slug: "demo" } } },
      { key: ["sessions", "card", "soon"], data: { slate: { available: false }, summary: { project_slug: "demo" } } },
      { key: ["sessions", "card", "off"], data: { slate: { available: true, slug: "other" } } },
      at("session", "on"),
    );
    emit("slate.updated", { slug: "demo", seq: 4 });
    expect(stale()).toEqual(json(["sessions", "card", "on"], ["sessions", "card", "soon"]));
  });

  it("a dispatch row reaches the cards of the sessions it names; one that names none reaches all", () => {
    seed(at("sessions", "card", "from"), at("sessions", "card", "to"), at("sessions", "card", "other"));
    emit("dispatch.updated", { seq: 1, act_from_session: "from", to_session: "to" });
    expect(stale()).toEqual(json(["sessions", "card", "from"], ["sessions", "card", "to"]));
    emit("dispatch.updated", { seq: 2, kind: "policy" });
    expect(stale()).toContain('["sessions","card","other"]');
  });
});

describe("what a capture leaves alone in memories and search", () => {
  realBridge();

  const search = (args: Record<string, unknown>) => ["search", JSON.stringify(args)];
  const everywhere = search({ q: "x", scope: "all" });
  const transcripts = search({ q: "x", scope: "all", category: "memory-session" });
  const inNotes = search({ q: "x", scope: "one", kb: "notes" });
  const inTranscripts = search({ q: "x", scope: "one", kb: "transcripts" });
  const related = ["memories", "related", "notes", "title"];
  const rail = ["memories", "rail", "all", ""];
  const memoryList = ["memories", { scope: "all" }];
  const lens = (sessionId: string) => ["memories", { scope: "all", sessionId }];

  it("re-runs no recall and no search that cannot return a transcript", () => {
    seed(...[everywhere, transcripts, inNotes, inTranscripts, related, rail, memoryList, lens("b"), lens("a")].map((k) => at(...k)));
    emit("session.captured", { kb: "transcripts", artifact_id: "x", session_id: "b" });
    emit("artifact.indexed", { kb: "transcripts", artifact_id: "x", path: "/data/x.html" });
    expect(stale()).toEqual(json(transcripts, inTranscripts, lens("b")));
  });

  it("an ordinary document still refreshes recall and every search that can see its corpus", () => {
    seed(...[everywhere, inNotes, inTranscripts, related, memoryList].map((k) => at(...k)));
    emit("artifact.indexed", { kb: "notes", artifact_id: "n", path: "/data/n.html" });
    expect(stale()).toEqual(json(everywhere, inNotes, related, memoryList));
  });

  it("only the first artifact.indexed after a capture is that capture landing", () => {
    seed(at(...related));
    emit("session.captured", { kb: "transcripts", artifact_id: "x", session_id: "b" });
    emit("artifact.indexed", { kb: "transcripts", artifact_id: "other", path: "/data/o.html" });
    expect(stale()).toEqual(json(related));
  });

  it("the recall ledger moves what shows recall counts, and only when it holds a recall", () => {
    const recalledBy = ["memories", "recalled-by", "mem", "m1"];
    seed(...[related, rail, memoryList, lens("b"), recalledBy].map((k) => at(...k)));
    emit("session.memory_recalls", { kb: "transcripts", session_id: "b", count: 0 });
    expect(stale()).toEqual([]);
    emit("session.memory_recalls", { kb: "transcripts", session_id: "b", count: 2 });
    expect(stale()).toEqual(json(memoryList, recalledBy));
  });

  it("the commit ledger moves the commits that cite a memory", () => {
    seed(at("memories", "committed-in", "mem", "m1"), at(...related));
    emit("session.memory_commits", { kb: "transcripts", session_id: "b", count: 1 });
    expect(stale()).toEqual(json(["memories", "committed-in", "mem", "m1"]));
  });
});

describe("what one indexed file reaches", () => {
  realBridge();

  it("leaves another corpus alone", () => {
    const families = ["docs", "doc", "tags", "facets", "folders", "edges", "timeline"];
    seed(...families.flatMap((f) => [at(f, "demo"), at(f, "other")]));
    emit("artifact.indexed", { kb: "demo", artifact_id: "a", path: "/data/a.html" });
    expect(stale()).toEqual(json(...families.map((f) => [f, "demo"])));
  });

  it("refetches the version timeline and code refs of that file only, and marks the other timelines", async () => {
    const own = mounted(["versions", "demo", "a"]);
    const other = mounted(["versions", "demo", "b"]);
    const refs = mounted(["codeRefs", "demo", "a"]);
    const otherRefs = mounted(["codeRefs", "demo", "b"]);
    const feed = mounted(["codeRefs", "demo", "::feed"]);
    emit("artifact.indexed", { kb: "demo", artifact_id: "a", path: "/data/a.html" });
    await settle();
    expect(own).toHaveBeenCalledTimes(1);
    expect(refs).toHaveBeenCalledTimes(1);
    expect(feed).toHaveBeenCalledTimes(1);
    expect(other).not.toHaveBeenCalled();
    expect(otherRefs).not.toHaveBeenCalled();
    expect(stale()).toEqual(json(["versions", "demo", "b"]));
  });

  it("refetches a folder listing only for a file in that folder", () => {
    const listing = (folder: string) => ["docs", "demo", "siblings", folder];
    seed(...["", "ideas", "ideas/old", "idea"].map((f) => at(...listing(f))));
    emit("artifact.indexed", { kb: "demo", artifact_id: "a", path: "/data/ideas/a.html" });
    expect(stale()).toEqual(json(listing(""), listing("ideas")));
  });

  it("covers every file of a burst with the trailing call", async () => {
    const second = mounted(["versions", "demo", "b"]);
    const third = mounted(["versions", "demo", "c"]);
    for (const id of ["a", "b", "c"]) {
      emit("artifact.indexed", { kb: "demo", artifact_id: id, path: `/data/${id}.html` });
    }
    await vi.advanceTimersByTimeAsync(2_000);
    expect(second).toHaveBeenCalledTimes(1);
    expect(third).toHaveBeenCalledTimes(1);
  });

  it("waits longer between two refetches of a deeply scrolled Library, and of nothing else", async () => {
    const deep = mounted(["docs", "demo", {}, 200], { pages: [1, 2, 3, 4], pageParams: [] });
    const doc = mounted(["doc", "demo", "a.html"]);
    emit("artifact.indexed", { kb: "demo", artifact_id: "a", path: "/data/a.html" });
    emit("artifact.indexed", { kb: "demo", artifact_id: "b", path: "/data/b.html" });
    await vi.advanceTimersByTimeAsync(2_000);
    expect(doc).toHaveBeenCalledTimes(2);
    expect(deep).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(4_500);
    expect(deep).toHaveBeenCalledTimes(2);
  });
});

describe("the lists of a terminal's Files tab", () => {
  realBridge();
  afterEach(() => {
    daemon.identity = { terminal: { files: { kb: "files" } } };
  });

  const kept = ["term", "files", "kept"];
  const shown = ["sessions", "knowledge", "memories", "s"];
  const indexed = (kb: string, id: string) => emit("artifact.indexed", { kb, artifact_id: id, path: `/data/${id}.html` });

  it("an indexed page of the files kb refetches the kept list, one of another kb does not", async () => {
    const list = mounted(kept);
    const folder = mounted(["term", "files", "t1", "up", ""]);
    indexed("notes", "n");
    await settle();
    expect(list).not.toHaveBeenCalled();
    indexed("files", "f");
    await settle();
    expect(list).toHaveBeenCalledTimes(1);
    // The folder of a terminal is not in kb: no event says anything about it.
    expect(folder).not.toHaveBeenCalled();
  });

  it("without a files kb, or before the daemon has said so, no event reaches the kept list", () => {
    seed(at(...kept));
    for (const identity of [{ terminal: { files: null } }, null]) {
      daemon.identity = identity;
      indexed("files", "f");
      emit("artifact.removed", { kb: "files", artifact_id: "f", path: "/data/f.html" });
    }
    expect(stale()).toEqual([]);
  });

  it("a document refetches what the session showed; a transcript that lands does not, nor the other lanes", async () => {
    const list = mounted(shown);
    const recalls = mounted(["sessions", "knowledge", "recalls", "s"]);
    emit("session.captured", { kb: "transcripts", artifact_id: "x", session_id: "other" });
    indexed("transcripts", "x");
    await vi.advanceTimersByTimeAsync(5_000);
    expect(list).not.toHaveBeenCalled();
    indexed("notes", "n");
    await settle();
    expect(list).toHaveBeenCalledTimes(1);
    expect(recalls).not.toHaveBeenCalled();
  });

  it("a burst gives one refetch at once and one after it, for each list", async () => {
    const list = mounted(kept);
    const docs = mounted(shown);
    for (let i = 0; i < 20; i++) indexed("files", `f${i}`);
    await settle();
    expect([list, docs].map((f) => f.mock.calls.length)).toEqual([1, 1]);
    await vi.advanceTimersByTimeAsync(5_000);
    expect([list, docs].map((f) => f.mock.calls.length)).toEqual([2, 2]);
  });
});

describe("a hidden tab", () => {
  realBridge();

  it("fetches nothing on events, then refetches each mounted stale query once when shown", async () => {
    const docs = mounted(["docs", "demo", {}, 200]);
    const card = mounted(["sessions", "card", "a"]);
    const conversation = mounted(["sessions", "conversation", "a"]);
    const untouched = mounted(["sessions", "card", "b"]);
    seed(at("doc", "demo", "a.html"));
    focusManager.setFocused(false);
    for (let i = 0; i < 5; i++) {
      emit("session.state", { session_id: "a" });
      emit("session.captured", { kb: "transcripts", artifact_id: `x${i}`, session_id: "a" });
      emit("artifact.indexed", { kb: "demo", artifact_id: "a", path: "/data/a.html" });
    }
    await settle();
    for (const read of [docs, card, conversation, untouched]) expect(read).not.toHaveBeenCalled();
    expect(stale()).toContain('["docs","demo",{},200]');

    focusManager.setFocused(true);
    await settle();
    for (const read of [docs, card, conversation]) expect(read).toHaveBeenCalledTimes(1);
    expect(untouched).not.toHaveBeenCalled();
    // Not mounted: stays marked for its next mount.
    expect(stale()).toEqual(json(["doc", "demo", "a.html"]));

    focusManager.setFocused(false);
    focusManager.setFocused(true);
    await settle();
    expect(docs).toHaveBeenCalledTimes(1);
  });

  // The answer of a fetch that began before the event may be older than the
  // event, and its success clears the stale mark.
  it("does not lose an event that arrives while a fetch is in flight", async () => {
    const answers: Array<(v: unknown) => void> = [];
    const read = mounted(["sessions", "card", "a"]);
    read.mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
    emit("session.state", { session_id: "a" });
    await settle();
    expect(read).toHaveBeenCalledTimes(1);

    focusManager.setFocused(false);
    emit("session.state", { session_id: "a" });
    answers[0]({ seen: "before the second event" });
    await settle();
    expect(read).toHaveBeenCalledTimes(1);
    expect(stale()).toEqual([]);

    focusManager.setFocused(true);
    await settle();
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("a resync reaches everything, fetched once on return", async () => {
    const docs = mounted(["docs", "demo", {}, 200]);
    const dispatch = mounted(["dispatch", "list"]);
    const card = mounted(["sessions", "card", "a"]);
    seed(at("anything", "else"));
    focusManager.setFocused(false);
    emitGap();
    await settle();
    for (const read of [docs, dispatch, card]) expect(read).not.toHaveBeenCalled();
    expect(stale()).toHaveLength(4);
    focusManager.setFocused(true);
    await settle();
    for (const read of [docs, dispatch, card]) expect(read).toHaveBeenCalledTimes(1);
    expect(stale()).toEqual(json(["anything", "else"]));
  });

  it("a daemon restart seen while hidden is refetched on return", async () => {
    const docs = mounted(["docs", "demo", {}, 200]);
    emitStatus("disconnected");
    emitStatus("idle");
    await settle();
    focusManager.setFocused(false);
    identityStartedAt = "t1";
    emitStatus("disconnected");
    emitStatus("idle");
    await settle();
    expect(docs).not.toHaveBeenCalled();
    focusManager.setFocused(true);
    await settle();
    expect(docs).toHaveBeenCalledTimes(1);
  });

  // The tab title count, the app badge and the OS notifications come from these
  // two reads, and a hidden tab still shows all three.
  it("still fetches the live sessions and the terminal list, on their events and on a resync", async () => {
    const live = mounted(["sessions", "live"]);
    const terms = mounted(["terms"]);
    focusManager.setFocused(false);
    emit("session.state", { session_id: "a" });
    emit("term.state", { id: "t1" });
    await settle();
    expect(live).toHaveBeenCalledTimes(1);
    expect(terms).toHaveBeenCalledTimes(1);
    emitGap();
    await settle();
    expect(live).toHaveBeenCalledTimes(2);
    expect(terms).toHaveBeenCalledTimes(2);
  });
});

// Scoping must not orphan a family: each entry here is reached by some event
// that names it, beside the resync that reaches everything.
describe("every bridged family still follows an event", () => {
  realBridge();

  const capture = { kb: "transcripts", artifact_id: "x", session_id: "s" };
  const file = { kb: "demo", artifact_id: "a", path: "/data/dir/a.html" };
  const cases: Array<[string, Record<string, unknown>, unknown[]]> = [
    ["artifact.indexed", file, ["docs", "demo", {}, 200]],
    ["artifact.indexed", file, ["docs", "demo", "siblings", "dir"]],
    ["artifact.removed", file, ["doc", "demo", "dir/a.html"]],
    ["artifact.indexed", file, ["versions", "demo", "a"]],
    ["artifact.indexed", file, ["codeRefs", "demo", "a"]],
    ["artifact.indexed", file, ["search", JSON.stringify({ q: "x", scope: "all" })]],
    ["artifact.indexed", file, ["memories", "related", "demo", ""]],
    ["artifact.indexed", file, ["sessions", "knowledge", "memories", "s"]],
    ["artifact.removed", file, ["sessions", "knowledge", "memories", "s"]],
    ["artifact.indexed", { ...file, kb: "files" }, ["term", "files", "kept"]],
    ["artifact.removed", { ...file, kb: "files" }, ["term", "files", "kept"]],
    ["memory.ingested", {}, ["memories", "rail", "all", ""]],
    ["memory.verdict", { kb: "memory", id: "m" }, ["memories", "rail", "all", ""]],
    ["memory.verdict", { kb: "memory", id: "m" }, ["sessions", "knowledge", "memories", "s"]],
    ["memory.verdict", { kb: "memory", id: "m" }, ["sessions", "knowledge", "recalls", "s"]],
    ["session.memory_served", { session_id: "s", n: 2 }, ["sessions", "knowledge", "recalls", "s"]],
    ["session.memory_recalls", { count: 1 }, ["memories", { scope: "all" }]],
    ["session.state", { session_id: "s" }, ["sessions", "live"]],
    ["session.captured", capture, ["sessions", "list"]],
    ["session.captured", capture, ["sessions", "card", "s"]],
    ["session.captured", capture, ["sessions", "conversation", "s"]],
    ["session.captured", capture, ["sessions", "files", "s"]],
    ["session.captured", capture, ["sessions", "commits", "s"]],
    ["session.captured", capture, ["sessions", "replay", "s", ""]],
    ["session.captured", capture, ["sessions", "outline", "s"]],
    ["session.captured", capture, ["sessions", "images", "s"]],
    ["session.captured", capture, ["sessions", "knowledge", "recalls", "s"]],
    ["session.captured", capture, ["sessions", "by-artifact", "transcripts", "y"]],
    ["session.captured", capture, ["session", "s"]],
    ["session.captured", capture, ["session-folders"]],
    ["session.captured", capture, ["artifact-sessions", "demo", "a"]],
    ["session.captured", capture, ["why", "demo", "a.html"]],
    ["session.captured", capture, ["changes", 0]],
  ];
  it.each(cases)("%s %j reaches %j", (type, payload, key) => {
    seed(at(...key));
    emit(type, payload);
    expect(stale()).toEqual(json(key));
  });

  it("a turn that got memories reads only what that session was given", () => {
    seed(
      at("sessions", "knowledge", "recalls", "s"),
      at("sessions", "knowledge", "recalls", "other"),
      at("sessions", "knowledge", "memories", "s"),
      at("memories", { scope: "all" }),
    );
    emit("session.memory_served", { session_id: "s", n: 2 });
    expect(stale()).toEqual(json(["sessions", "knowledge", "recalls", "s"]));
  });
});
