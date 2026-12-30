// TERMEXPAND - the Expand control's decision: the exact byte, the harness gate, the disabled reasons and their order.

import { describe, expect, it } from "vitest";
import {
  EXPAND_BYTES,
  EXPAND_REASON_BLOCKED,
  EXPAND_REASON_NOT_LIVE,
  EXPAND_REASON_READ,
  expandState,
  extraKeyState,
} from "./expandKey";

const REQ = { kind: "question" } as never;

describe("EXPAND_BYTES", () => {
  it("is exactly Ctrl-O", () => {
    expect(EXPAND_BYTES).toBe("\x0f");
    expect(EXPAND_BYTES.length).toBe(1);
    expect(EXPAND_BYTES.charCodeAt(0)).toBe(15);
  });
});

describe("expandState", () => {
  it.each(["codex", "grok", ""])("%j is not offered, whatever the state", (harness) => {
    for (const phase of ["live", "reconnecting", "ended"]) {
      for (const blocked of [false, true]) {
        expect(expandState({ harness, phase, blocked }), `${harness}/${phase}/${blocked}`).toEqual({ offered: false });
      }
    }
    expect(expandState({ harness, phase: "live", request: REQ })).toEqual({ offered: false });
  });

  it.each(["claude", "omp"])("%s, live, not blocked: enabled; ended or read: off with the reason", (harness) => {
    expect(expandState({ harness, phase: "live", blocked: false })).toEqual({ offered: true, enabled: true });
    expect(expandState({ harness, phase: "ended" })).toEqual({ offered: true, enabled: false, reason: EXPAND_REASON_NOT_LIVE });
    expect(expandState({ harness, phase: "live", mode: "read" })).toEqual({ offered: true, enabled: false, reason: EXPAND_REASON_READ });
  });

  it("omp unfolds the command it asks to run: on during an approval, off in every other question", () => {
    const asks = (kind: "permission" | "question" | "plan", phase = "live") => expandState({ harness: "omp", phase, blocked: true, request: { kind } });
    expect(asks("permission")).toEqual({ offered: true, enabled: true });
    expect(asks("permission", "ended")).toEqual({ offered: true, enabled: false, reason: EXPAND_REASON_NOT_LIVE });
    for (const kind of ["question", "plan"] as const) expect(asks(kind), kind).toEqual({ offered: true, enabled: false, reason: EXPAND_REASON_BLOCKED });
    // Blocked, and nobody said on what.
    expect(expandState({ harness: "omp", phase: "live", blocked: true })).toEqual({ offered: true, enabled: false, reason: EXPAND_REASON_BLOCKED });
  });

  it("claude: off in an approval too", () => {
    for (const kind of ["permission", "question", "plan"] as const) {
      expect(expandState({ harness: "claude", phase: "live", blocked: true, request: { kind } }), kind).toEqual({ offered: true, enabled: false, reason: EXPAND_REASON_BLOCKED });
    }
  });

  it("claude, live, not blocked: enabled", () => {
    expect(expandState({ harness: "claude", phase: "live", blocked: false })).toEqual({ offered: true, enabled: true });
    expect(expandState({ harness: "claude", phase: "live" })).toEqual({ offered: true, enabled: true });
    expect(expandState({ harness: "claude", phase: "live", mode: "watch" })).toEqual({ offered: true, enabled: true });
  });

  it("claude blocked, or with a pending request, is disabled with the blocked reason even when not live", () => {
    for (const phase of ["live", "reconnecting", "ended"]) {
      expect(expandState({ harness: "claude", phase, blocked: true })).toEqual({ offered: true, enabled: false, reason: EXPAND_REASON_BLOCKED });
      expect(expandState({ harness: "claude", phase, request: REQ })).toEqual({ offered: true, enabled: false, reason: EXPAND_REASON_BLOCKED });
    }
    expect(expandState({ harness: "claude", phase: "live", blocked: true, mode: "read" })).toMatchObject({ reason: "Waiting on your answer" });
  });

  it("claude not live: Not attached", () => {
    for (const phase of ["reconnecting", "ended", "expired", "blocked", "sleeping"]) {
      expect(expandState({ harness: "claude", phase, blocked: false })).toEqual({ offered: true, enabled: false, reason: EXPAND_REASON_NOT_LIVE });
    }
    expect(EXPAND_REASON_NOT_LIVE).toBe("Not attached");
  });

  it("phone Read mode: Switch to Watch, after the live check", () => {
    expect(expandState({ harness: "claude", phase: "live", mode: "read" })).toEqual({ offered: true, enabled: false, reason: EXPAND_REASON_READ });
    expect(expandState({ harness: "claude", phase: "ended", mode: "read" })).toMatchObject({ reason: EXPAND_REASON_NOT_LIVE });
    expect(EXPAND_REASON_READ).toBe("Switch to Watch to use this");
  });
});

describe("extraKeyState", () => {
  it("on with a live terminal, off with the reason without one or in Read", () => {
    expect(extraKeyState({ phase: "live" })).toEqual({ enabled: true });
    expect(extraKeyState({ phase: "live", mode: "watch" })).toEqual({ enabled: true });
    expect(extraKeyState({ phase: "reconnecting" })).toEqual({ enabled: false, reason: EXPAND_REASON_NOT_LIVE });
    expect(extraKeyState({ phase: "live", mode: "read" })).toEqual({ enabled: false, reason: EXPAND_REASON_READ });
  });
});
