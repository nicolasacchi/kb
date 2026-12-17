// TERMEXPAND - the Expand control's decision: the exact byte, the harness gate, the disabled reasons and their order.

import { describe, expect, it } from "vitest";
import {
  EXPAND_BYTES,
  EXPAND_REASON_BLOCKED,
  EXPAND_REASON_NOT_LIVE,
  EXPAND_REASON_READ,
  expandState,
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
  it.each(["omp", "codex", "grok", ""])("%j is not offered, whatever the state", (harness) => {
    for (const phase of ["live", "reconnecting", "ended"]) {
      for (const blocked of [false, true]) {
        expect(expandState({ harness, phase, blocked }), `${harness}/${phase}/${blocked}`).toEqual({ offered: false });
      }
    }
    expect(expandState({ harness, phase: "live", request: REQ })).toEqual({ offered: false });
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
