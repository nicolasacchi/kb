import { describe, expect, it } from "vitest";
import type { DispatchAct, DispatchKind } from "../api/dispatch";
import {
  MAX_INDENT,
  BANNER_DELIVERED_SECS,
  bannerActs,
  boardHref,
  boardAsk,
  boardHolds,
  boardPermission,
  buildBoardFilter,
  chainStoppable,
  chainSummaries,
  controlledSessions,
  filterActs,
  handOverEnds,
  isExpiredLocally,
  isPending,
  leftText,
  pendingCount,
  secondsLeft,
  parseBoardFilter,
  permHeld,
  resumeCostText,
  stopChainConfirmBody,
  mergeActs,
  needsYou,
  senderParts,
  sessionToggles,
  stateTone,
  targetText,
  threadRows,
} from "./dispatchBoard";

function act(seq: number, over: Partial<DispatchAct> & { kind?: DispatchKind } = {}): DispatchAct {
  return {
    seq,
    id: `d-${seq}`,
    at: 1000 + seq,
    kind: "send",
    actor: { label: "claimed", kind: "session", id: `s-${seq}`, harness: "claude", strength: "claimed" },
    to: { session_id: "s-target", harness: "omp", cwd_basename: "repo" },
    parent: null,
    depth: 0,
    root: `d-${seq}`,
    consent: "operator",
    state: "queued",
    unconfirmed: false,
    text: "",
    ...over,
  };
}

describe("needsYou", () => {
  it("lists only pending-operator deliverable acts, OLDEST first", () => {
    const acts = [
      act(5, { state: "pending-operator", at: 500 }),
      act(2, { state: "pending-operator", at: 200 }),
      act(3, { state: "queued" }),
      act(4, { state: "pending-operator", at: 200 }),
      // The operator's own rows are never "needs you".
      act(6, { kind: "policy", state: "pending-operator" }),
    ];
    expect(needsYou(acts).map((a) => a.id)).toEqual(["d-2", "d-4", "d-5"]);
  });

  it("is empty when nothing waits", () => {
    expect(needsYou([act(1), act(2, { state: "delivered" })])).toEqual([]);
  });
});

describe("threadRows", () => {
  const chain = [
    act(1, { kind: "start", root: "d-1" }),
    act(2, { parent: "d-1", root: "d-1", depth: 1 }),
    act(3, { parent: "d-2", root: "d-1", depth: 2 }),
    act(4, { parent: "d-1", root: "d-1", depth: 1 }),
    act(9, { root: "d-9" }),
  ];

  it("keeps a thread together under its root, children oldest first, indented by depth", () => {
    const rows = threadRows(chain);
    // The newest thread (d-9) first; then the chain in tree order.
    expect(rows.map((r) => r.act.id)).toEqual(["d-9", "d-1", "d-2", "d-3", "d-4"]);
    expect(rows.map((r) => r.indent)).toEqual([0, 0, 1, 2, 1]);
  });

  it("caps the indent at the ledger's depth cap", () => {
    const deep = [act(1), act(2, { parent: "d-1", depth: 7, root: "d-1" })];
    expect(threadRows(deep).map((r) => r.indent)).toEqual([0, MAX_INDENT]);
  });

  it("starts a thread of its own for an act whose parent is not on the page", () => {
    const rows = threadRows([act(5, { parent: "d-1", depth: 1, root: "d-1" })]);
    expect(rows).toHaveLength(1);
    expect(rows[0].indent).toBe(1);
  });

  it("does not list policy or rule rows (they are toggles, not rows)", () => {
    const rows = threadRows([act(1), act(2, { kind: "policy" }), act(3, { kind: "rule" }), act(4, { kind: "stop" })]);
    expect(rows.map((r) => r.act.id).sort()).toEqual(["d-1", "d-4"]);
  });
});

describe("labels", () => {
  it("shows the stored label and never says verified", () => {
    const claimed = senderParts(act(1));
    expect(claimed).toEqual({ label: "claimed", who: "claude s-1" });
    const op = senderParts(
      act(2, { actor: { label: "operator", kind: "operator", id: "operator-1", harness: "", strength: "operator" } }),
    );
    expect(op).toEqual({ label: "operator", who: "operator-1" });
    // Any label this client does not know reads as the restrictive one.
    const odd = senderParts(act(3, { actor: { label: "verified" as never, kind: "session", id: "x", harness: "", strength: "?" } }));
    expect(odd.label).toBe("claimed");
    expect(odd.who).toBe("? x");
  });

  it("names the target by harness, session and cwd", () => {
    expect(targetText(act(1))).toBe("omp s-target (repo)");
    expect(targetText(act(2, { to: { harness: "claude", cwd_basename: "other" } }))).toBe("claude new session (other)");
    expect(targetText(act(3, { to: undefined }))).toBe("-");
  });

  it("tones every state without a verdict word", () => {
    expect(stateTone("pending-operator")).toBe("pending");
    expect(stateTone("queued")).toBe("queued");
    expect(stateTone("delivered")).toBe("live");
    expect(stateTone("replied")).toBe("done");
    expect(stateTone("refused:denied")).toBe("bad");
    expect(stateTone("expired")).toBe("bad");
  });
});

describe("controls", () => {
  it("offers hands-off for every session on the board, plus any already hands-off", () => {
    const acts = [act(1), act(2, { actor: { label: "claimed", kind: "session", id: "s-two", harness: "omp", strength: "claimed" } })];
    const t = sessionToggles(acts, { paused: false, hands_off: ["s-old", "s-target"] });
    expect(t.map((s) => s.id)).toEqual(["s-old", "s-target", "s-1", "s-two"]);
    expect(t.filter((s) => s.handsOff).map((s) => s.id)).toEqual(["s-old", "s-target"]);
  });

  it("works with no policy loaded", () => {
    expect(sessionToggles([act(1)], null).every((s) => !s.handsOff)).toBe(true);
  });

  it("offers stop-chain only while an undelivered act sits in the thread", () => {
    const acts = [act(1, { state: "delivered" }), act(2, { parent: "d-1", root: "d-1", depth: 1, state: "queued" })];
    expect(chainStoppable(acts, "d-1")).toBe(true);
    expect(chainStoppable([acts[0]], "d-1")).toBe(false);
    expect(chainStoppable(acts, "d-9")).toBe(false);
  });

  it("merges reads by id, newest first, later list wins", () => {
    const a = act(1, { state: "pending-operator" });
    const b = act(1, { state: "queued" });
    const merged = mergeActs([a, act(2)], [b]);
    expect(merged.map((x) => x.id)).toEqual(["d-2", "d-1"]);
    expect(merged[1].state).toBe("queued");
  });
});

describe("DISP24 board filter", () => {
  it("parses session and root, drops anything that is not a plain id token", () => {
    expect(parseBoardFilter("")).toEqual({});
    expect(parseBoardFilter("?session=s-demo.1_x")).toEqual({ session: "s-demo.1_x" });
    expect(parseBoardFilter("session=s-1&root=d-9")).toEqual({ session: "s-1", root: "d-9" });
    expect(parseBoardFilter("?session=a%20b&root=d%2F9")).toEqual({});
    expect(parseBoardFilter("?session=&root=")).toEqual({});
    expect(parseBoardFilter(`?session=${"x".repeat(129)}`)).toEqual({});
    expect(parseBoardFilter(`?session=${"x".repeat(128)}`)).toEqual({ session: "x".repeat(128) });
    expect(parseBoardFilter("?other=1&root=d-1")).toEqual({ root: "d-1" });
  });

  it("builds a canonical query and round-trips", () => {
    expect(buildBoardFilter({})).toBe("");
    expect(buildBoardFilter({ session: "s-1" })).toBe("session=s-1");
    expect(buildBoardFilter({ root: "d-9", session: "s-1" })).toBe("session=s-1&root=d-9");
    expect(buildBoardFilter({ session: "bad token" })).toBe("");
    for (const f of [{}, { session: "s-1" }, { root: "d-2" }, { session: "s-1", root: "d-2" }]) {
      expect(parseBoardFilter(buildBoardFilter(f))).toEqual(f);
    }
    expect(boardHref({})).toBe("/dispatch");
    expect(boardHref({ session: "s-1" })).toBe("/dispatch?session=s-1");
  });

  it("filters by chain root, and by session as sender or target of any act of a chain", () => {
    const acts = [
      act(1, { actor: { label: "claimed", kind: "session", id: "s-a", harness: "claude", strength: "claimed" }, to: { session_id: "s-b", harness: "omp", cwd_basename: "" } }),
      act(2, { parent: "d-1", root: "d-1", depth: 1, actor: { label: "claimed", kind: "session", id: "s-b", harness: "omp", strength: "claimed" }, to: { session_id: "s-c", harness: "omp", cwd_basename: "" } }),
      act(3, { to: { session_id: "s-z", harness: "omp", cwd_basename: "" } }),
    ];
    expect(filterActs(acts, {}).map((a) => a.id)).toEqual(["d-1", "d-2", "d-3"]);
    expect(filterActs(acts, { root: "d-1" }).map((a) => a.id)).toEqual(["d-1", "d-2"]);
    expect(filterActs(acts, { session: "s-c" }).map((a) => a.id)).toEqual(["d-1", "d-2"]);
    expect(filterActs(acts, { session: "s-z" }).map((a) => a.id)).toEqual(["d-3"]);
    expect(filterActs(acts, { session: "s-none" })).toEqual([]);
    expect(filterActs(acts, { session: "s-z", root: "d-1" })).toEqual([]);
  });
});

describe("DISP24 chain summaries", () => {
  const chain = [
    act(1, { kind: "start", state: "delivered" }),
    act(2, { parent: "d-1", root: "d-1", depth: 1, state: "queued" }),
    act(3, { parent: "d-2", root: "d-1", depth: 2, state: "pending-operator" }),
    act(4, { parent: "d-3", root: "d-1", depth: 3, state: "replied" }),
    act(5, { state: "cancelled" }),
    act(6, { kind: "policy", root: "d-6" }),
  ];

  it("counts children, open, undelivered and depth per root, skipping policy rows", () => {
    const sums = chainSummaries(chain);
    expect(sums.map((s) => s.root)).toEqual(["d-1", "d-5"]);
    expect(sums[0]).toEqual({ root: "d-1", actor: "claude s-1", children: 3, open: 3, undelivered: 2, depth: 3 });
    expect(sums[1]).toEqual({ root: "d-5", actor: "claude s-5", children: 0, open: 0, undelivered: 0, depth: 0 });
  });

  it("falls back to the oldest act of a chain whose root is off the page", () => {
    const orphan = [act(8, { parent: "d-2", root: "d-2", depth: 1 }), act(9, { parent: "d-8", root: "d-2", depth: 2 })];
    const [s] = chainSummaries(orphan);
    expect(s.root).toBe("d-2");
    expect(s.actor).toBe("claude s-8");
    expect(s.children).toBe(1);
  });
});

describe("DISP24 stop-chain confirm text", () => {
  it("says how many undelivered acts stop and that terminals are not killed", () => {
    expect(stopChainConfirmBody(0, "d-1")).toBe(
      "No act in chain d-1 is waiting to be delivered, so nothing will be cancelled. Acts already delivered are not recalled, and running terminals are NOT killed.",
    );
    expect(stopChainConfirmBody(1, "d-1")).toBe(
      "This cancels 1 undelivered act in chain d-1. Acts already delivered are not recalled, and running terminals are NOT killed.",
    );
    expect(stopChainConfirmBody(2, "d-1")).toBe(
      "This cancels 2 undelivered acts in chain d-1. Acts already delivered are not recalled, and running terminals are NOT killed.",
    );
  });
});

describe("DISP24 controlled sessions and banner acts", () => {
  it("names the sessions with a pending-operator or queued deliverable act addressed to them", () => {
    const acts = [
      act(1, { state: "queued", to: { session_id: "s-a", harness: "omp", cwd_basename: "" } }),
      act(2, { state: "pending-operator", to: { session_id: "s-b", harness: "omp", cwd_basename: "" } }),
      act(3, { state: "delivered", to: { session_id: "s-c", harness: "omp", cwd_basename: "" } }),
      act(4, { state: "queued", to: { harness: "omp", cwd_basename: "" } }),
      act(5, { state: "queued", kind: "policy", to: { session_id: "s-d", harness: "omp", cwd_basename: "" } }),
    ];
    expect([...controlledSessions(acts)].sort()).toEqual(["s-a", "s-b"]);
    expect(controlledSessions([]).size).toBe(0);
  });

  it("holds a session an open act is addressed to, or whose own permission request waits there", () => {
    const from = (id: string) => ({ label: "claimed" as const, kind: "session" as const, id, harness: "claude", strength: "claimed" });
    const answers = { tool: "Bash", args_sha: "x", args_scrubbed: "cargo test" };
    expect(boardHolds([act(1, { state: "queued" })], "s-target")).toBe(true);
    expect(boardHolds([act(1, { state: "queued" })], "s-1")).toBe(false);
    const request = act(2, { kind: "answer", state: "pending-operator", actor: from("s-a"), to: undefined, answers });
    expect(boardHolds([request], "s-a")).toBe(true);
    expect(boardHolds([request], "s-b")).toBe(false);
    // Answered, or an agent's proposal about somebody else's request: not its own wait.
    expect(boardHolds([{ ...request, state: "replied" }], "s-a")).toBe(false);
    expect(boardHolds([{ ...request, parent: "d-9" }], "s-a")).toBe(false);
  });

  it("a decided request that did not reach its session is held still; the act to open is one that can be answered now", () => {
    const from = (id: string) => ({ label: "claimed" as const, kind: "session" as const, id, harness: "claude", strength: "claimed" });
    const answers = { tool: "Bash", args_sha: "x", args_scrubbed: "cargo test" };
    const request = act(2, { kind: "answer", state: "pending-operator", actor: from("s-a"), to: undefined, answers });
    const decided = { ...request, state: "queued" };
    expect(boardHolds([decided], "s-a")).toBe(true);
    expect([...permHeld([decided])]).toEqual(["s-a"]);
    expect([...permHeld([{ ...request, state: "delivered" }, act(1, { state: "queued" })])]).toEqual([]);
    expect(boardAsk([request], "s-a")).toBe("d-2");
    // Decided, or a message on its way: nothing to answer there.
    expect(boardAsk([decided], "s-a")).toBeNull();
    expect(boardAsk([act(1, { state: "queued" })], "s-target")).toBeNull();
    expect(boardAsk([{ ...request, parent: "d-9" }], "s-a")).toBeNull();
    const question = { questions: [{ header: "", question: "Which?", options: ["a"] }] };
    const asked = act(3, { kind: "ask", state: "queued", actor: from("s-a"), question });
    expect(boardAsk([asked], "s-a")).toBe("d-3");
    expect(boardAsk([asked], "s-b")).toBeNull();
    expect(boardAsk([{ ...asked, state: "replied" }], "s-a")).toBeNull();
    // A card that an earlier question left behind is not where this one is answered.
    expect(boardAsk([asked], "s-a", "permission")).toBeNull();
    expect(boardAsk([asked, request], "s-a", "permission")).toBe("d-2");
    expect(boardAsk([request], "s-a", "question")).toBeNull();
    expect(boardAsk([request], "s-a", "plan")).toBe("d-2");
    expect(boardAsk([asked], "s-a", "question")).toBe("d-3");
  });

  it("a decision that no hook came for holds its session no longer: the next question can be answered", () => {
    const decided = act(2, {
      kind: "answer",
      state: "queued",
      state_at: 100,
      to: { session_id: "s-a", harness: "claude", cwd_basename: "" },
      answers: { tool: "Bash", args_sha: "x", args_scrubbed: "cargo test" },
    });
    expect(handOverEnds(decided)).toBe(110_000);
    expect([boardHolds([decided], "s-a", 109_000), boardHolds([decided], "s-a", 110_000)]).toEqual([true, false]);
    expect([permHeld([decided], 109_000).has("s-a"), permHeld([decided], 110_000).has("s-a")]).toEqual([true, false]);
    // A message on its way has no such limit, nor has a request that waits for the operator.
    expect(boardHolds([act(1, { state: "queued", state_at: 100 })], "s-target", 999_000)).toBe(true);
    expect(boardHolds([{ ...decided, state: "pending-operator" }], "s-a", 999_000)).toBe(true);
  });

  it("lists in-flight acts addressed to the session, newest first, never another session's", () => {
    const to = (sid: string) => ({ session_id: sid, harness: "omp", cwd_basename: "" });
    const acts = [
      act(1, { state: "queued", to: to("s-a") }),
      act(2, { state: "delivered", to: to("s-a") }),
      act(3, { state: "replied", to: to("s-a") }),
      act(4, { state: "queued", to: to("s-b") }),
      act(5, { state: "pending-operator", to: to("s-a") }),
    ];
    expect(bannerActs(acts, "s-a", 1_010_000).map((a) => a.id)).toEqual(["d-5", "d-2", "d-1"]);
  });

  it("an answered permission request leaves the banner at once: delivered is its last state", () => {
    const perm = act(1, {
      kind: "answer",
      to: { session_id: "s-a", harness: "claude", cwd_basename: "" },
      answers: { tool: "Bash", args_sha: "x", args_scrubbed: "cargo test" },
      state: "pending-operator",
      state_at: 1001,
    });
    const ids = (a: DispatchAct, nowMs: number) => bannerActs([a], "s-a", nowMs).map((x) => x.id);
    expect(ids(perm, 9_000_000)).toEqual(["d-1"]);
    expect(ids({ ...perm, state: "queued" }, 1_002_000)).toEqual(["d-1"]);
    // Decided and nobody came for it, and decided and handed over.
    expect(ids({ ...perm, state: "queued" }, 1_011_000)).toEqual([]);
    expect(ids({ ...perm, state: "delivered" }, 1_002_000)).toEqual([]);
  });

  it("a message that arrived is named for a minute, one still on its way for as long as it takes", () => {
    const sent = act(1, { state: "delivered", state_at: 2000 });
    const end = (2000 + BANNER_DELIVERED_SECS) * 1000;
    expect(bannerActs([sent], "s-target", end - 1)).toHaveLength(1);
    expect(bannerActs([sent], "s-target", end)).toHaveLength(0);
    // An older daemon says no time of the state: the time of the act counts.
    expect(bannerActs([{ ...sent, state_at: undefined }], "s-target", (1001 + BANNER_DELIVERED_SECS) * 1000)).toHaveLength(0);
    expect(bannerActs([{ ...sent, state: "queued" }], "s-target", end * 2)).toHaveLength(1);
  });
});

describe("DISP31 consent window", () => {
  const NOW_MS = 1_000_000 * 1000;
  const waiting = (seq: number, left: number, over: Partial<DispatchAct> = {}) =>
    act(seq, { state: "pending-operator", expires_at: 1_000_000 + left, ...over });

  it("a pending stop waits for a tap too, a policy row never does", () => {
    expect(isPending({ kind: "stop", state: "pending-operator" })).toBe(true);
    expect(isPending({ kind: "policy", state: "pending-operator" })).toBe(false);
    expect(isPending({ kind: "send", state: "queued" })).toBe(false);
    expect(needsYou([act(1, { kind: "stop", state: "pending-operator" })]).map((a) => a.id)).toEqual(["d-1"]);
  });

  it("counts seconds left from expires_at and treats zero as expired", () => {
    expect(secondsLeft(waiting(1, 90), NOW_MS)).toBe(90);
    expect(isExpiredLocally(waiting(1, 1), NOW_MS)).toBe(false);
    expect(isExpiredLocally(waiting(1, 0), NOW_MS)).toBe(true);
    expect(isExpiredLocally(waiting(1, -5), NOW_MS)).toBe(true);
    // No window from the daemon: never expired locally.
    expect(secondsLeft(act(1, { state: "pending-operator" }), NOW_MS)).toBeNull();
    expect(isExpiredLocally(act(1, { state: "pending-operator" }), NOW_MS)).toBe(false);
  });

  it("the chip counts only pending acts whose window is still open", () => {
    const acts = [
      waiting(1, 120),
      waiting(2, 0),
      waiting(3, 30, { kind: "stop" }),
      act(4, { state: "queued", expires_at: 1_000_999 }),
      act(5, { state: "pending-operator" }),
    ];
    expect(pendingCount(acts, NOW_MS)).toBe(3);
    expect(pendingCount([], NOW_MS)).toBe(0);
  });

  it("writes the time left as m:ss and says expired at zero", () => {
    expect(leftText(300)).toBe("5:00");
    expect(leftText(247)).toBe("4:07");
    expect(leftText(9)).toBe("0:09");
    expect(leftText(0)).toBe("expired");
    expect(leftText(-3)).toBe("expired");
  });

  it("?pending=1 is a board filter that narrows the acts to those waiting", () => {
    expect(parseBoardFilter("?pending=1")).toEqual({ pending: true });
    expect(parseBoardFilter("?pending=yes")).toEqual({});
    expect(parseBoardFilter("?pending=1&root=d-1")).toEqual({ pending: true, root: "d-1" });
    expect(buildBoardFilter({ pending: true })).toBe("pending=1");
    expect(boardHref({ pending: true })).toBe("/dispatch?pending=1");
    const acts = [act(1, { state: "pending-operator" }), act(2, { state: "queued" }), act(3, { kind: "stop", state: "pending-operator" })];
    expect(filterActs(acts, { pending: true }).map((a) => a.id)).toEqual(["d-1", "d-3"]);
    expect(filterActs(acts, {}).length).toBe(3);
  });
});

describe("DISP32 resume cost line", () => {
  it("names the segments and, only when known, the size", () => {
    expect(resumeCostText({ segments: 3, bytes: 32 * 1024 * 1024 })).toBe(
      "Resumes a finished session: 3 segments, ~32.0 MiB",
    );
    expect(resumeCostText({ segments: 1 })).toBe("Resumes a finished session: 1 segment");
    expect(resumeCostText({ segments: 2 })).not.toContain("MiB");
  });

  it("a pending resume is a deliverable act that needs the operator", () => {
    expect(isPending({ kind: "resume", state: "pending-operator" })).toBe(true);
    expect(isPending({ kind: "resume", state: "queued" })).toBe(false);
  });
});

describe("boardPermission", () => {
  const NOW_MS = 2_000_000;
  const ask = (seq: number, args: string, over: Partial<DispatchAct> = {}): DispatchAct =>
    act(seq, {
      kind: "answer",
      state: "pending-operator",
      actor: { label: "claimed", kind: "session", id: "s-a", harness: "claude", strength: "claimed" },
      to: { session_id: "s-a", harness: "claude", cwd_basename: "repo" },
      answers: { tool: "Bash", args_sha: `sha-${seq}`, args_scrubbed: args },
      ...over,
    });
  const of = (acts: DispatchAct[], row: { tool?: string; line?: string } = { tool: "bash" }): string | undefined =>
    boardPermission(acts, { session_id: "s-a", ...row }, NOW_MS)?.id;

  it("is the session's own request that waits, of the tool that its row names", () => {
    expect(of([ask(1, "ls")])).toBe("d-1");
    expect(of([ask(1, "ls")], { tool: "Edit" })).toBeUndefined();
    expect(of([ask(1, "ls")], {})).toBe("d-1");
  });

  it("of two helpers' requests it is the one whose command the row reports, else the oldest", () => {
    const two = [ask(1, "ls -la"), ask(2, "cargo test --all")];
    expect(of(two, { tool: "Bash", line: "cargo test" })).toBe("d-2");
    expect(of(two)).toBe("d-1");
  });

  it("is never another session's, an agent's proposal, a decided one or one whose time is up", () => {
    const other = { session_id: "s-b", harness: "claude", cwd_basename: "repo" };
    expect(of([ask(1, "ls", { to: other })])).toBeUndefined();
    expect(of([ask(1, "ls", { parent: "d-9" })])).toBeUndefined();
    expect(of([ask(1, "ls", { state: "queued" })])).toBeUndefined();
    expect(of([ask(1, "ls", { expires_at: NOW_MS / 1000 })])).toBeUndefined();
    expect(of([act(1, { state: "pending-operator" })])).toBeUndefined();
  });
});
