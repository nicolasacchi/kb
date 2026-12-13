import { describe, expect, it } from "vitest";
import type { DispatchAct, DispatchKind } from "../api/dispatch";
import {
  MAX_INDENT,
  chainStoppable,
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
