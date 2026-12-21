// CVVIEW - the pure state of the Conversation view.

import { describe, expect, it } from "vitest";
import type { Turn } from "../../api/generated/Turn";
import {
  answerText,
  cappedRaw,
  captureFailure,
  chipCount,
  footerKind,
  isStaleCapture,
  promptText,
  RAW_CAP_CHARS,
  STALE_CAPTURE_SECS,
  statesFromPrefs,
  wheelDeltaPx,
} from "./convState";
import { dragStripRows } from "./ConvViewDivider";

const GEN = "1700000000-9";
const human = (since: number) => ({ holder: "human" as const, since_unix: since, blocked: false });

const mk = (role: "human" | "assistant", items: Turn["items"]): Turn =>
  ({ id: "t-x", ordinal: 1, role, ts: null, sidechain: false, agent_id: null, items, raw_lines: [] }) as Turn;

describe("stale capture", () => {
  it("is human-held AND the capture is older than the turn's end by more than the limit", () => {
    expect(STALE_CAPTURE_SECS).toBe(120);
    expect(isStaleCapture(human(1_700_000_000 + 121), GEN)).toBe(true);
    expect(isStaleCapture(human(1_700_000_000 + 120), GEN)).toBe(false);
  });
  it("is never stale for an agent-held row, a missing row or an unparsable gen", () => {
    expect(isStaleCapture({ holder: "agent", since_unix: 1_700_009_999, blocked: false }, GEN)).toBe(false);
    expect(isStaleCapture(undefined, GEN)).toBe(false);
    expect(isStaleCapture(human(1_700_009_999), "weird")).toBe(false);
    expect(isStaleCapture(human(1_700_009_999), undefined)).toBe(false);
  });
});

describe("footerKind", () => {
  it("blocked beats working beats stale beats idle", () => {
    expect(footerKind({ holder: "agent", since_unix: 1, blocked: true }, GEN)).toBe("blocked");
    expect(footerKind({ holder: "agent", since_unix: 1, blocked: false }, GEN)).toBe("working");
    expect(footerKind(human(1_700_000_500), GEN)).toBe("stale");
    expect(footerKind(human(1_700_000_010), GEN)).toBe("idle");
    expect(footerKind(undefined, GEN)).toBe("idle");
  });
});

describe("CAPFIX footerKind capture-refused", () => {
  const withCap = (state: "ok" | "refused" | "failed", extra: Record<string, unknown> = {}) => ({
    holder: "human" as const,
    since_unix: 1_700_000_500,
    blocked: false,
    status: { capture: { state, ...(state === "refused" ? { reason: "over_cap" as const } : {}) } },
    ...extra,
  });
  it("sits below blocked and above working, stalled, stale and idle", () => {
    expect(footerKind(withCap("refused", { blocked: true }), GEN)).toBe("blocked");
    expect(footerKind(withCap("refused", { holder: "agent" }), GEN)).toBe("capture-refused");
    expect(footerKind(withCap("failed", { holder: "agent", state: "stalled" }), GEN)).toBe("capture-refused");
    expect(footerKind(withCap("refused"), GEN)).toBe("capture-refused");
  });
  it("an ok note, no note or a status without a capture changes nothing", () => {
    expect(footerKind(withCap("ok"), GEN)).toBe("stale");
    expect(footerKind({ ...human(1_700_000_010), status: {} }, GEN)).toBe("idle");
    expect(captureFailure(withCap("ok"))).toBeUndefined();
    expect(captureFailure(undefined)).toBeUndefined();
    expect(captureFailure(withCap("failed"))?.state).toBe("failed");
  });
});

describe("raw result cap", () => {
  it("passes a small result through and cuts a huge one at the cap, saying so", () => {
    expect(cappedRaw("abc")).toEqual({ text: "abc", truncated: false });
    const big = cappedRaw("x".repeat(RAW_CAP_CHARS + 5));
    expect(big.truncated).toBe(true);
    expect(big.text.length).toBe(RAW_CAP_CHARS);
    expect(RAW_CAP_CHARS).toBe(200_000);
  });
});

describe("copy texts", () => {
  it("an answer is the assistant prose only: tool output and thinking are not in it", () => {
    const t = mk("assistant", [
      { item: "Prose", text: "first" },
      { item: "ToolCall", name: "Bash", kind: "shell", headline: "ls", input_view: {} as never, result: { preview: "p", is_error: false, raw: "SECRET OUTPUT" }, unpaired: false, path_for_link: null },
      { item: "Prose", text: "second" },
    ]);
    expect(answerText(t)).toBe("first\n\nsecond");
    expect(answerText(mk("human", [{ item: "Prose", text: "hi" }]))).toBe("");
  });
  it("a prompt is what the operator typed, slash commands included", () => {
    const t = mk("human", [
      { item: "Command", name: "/review", args: "now", stdout: null },
      { item: "Prose", text: "please" },
    ]);
    expect(promptText(t)).toBe("/review now\n\nplease");
    expect(promptText(mk("assistant", [{ item: "Prose", text: "x" }]))).toBe("");
  });
});

describe("kind states from prefs", () => {
  it("defaults, overridden only by valid stored values", () => {
    expect(statesFromPrefs({})).toEqual({ mine: "open", claude: "open", thinking: "folded", shell: "folded", tools: "folded" });
    // A record stored before the Thinking chip existed has no `thinking`: it reads as folded.
    expect(statesFromPrefs({ shell: "open", tools: "garbage", mine: "folded" })).toEqual({
      mine: "folded",
      claude: "open",
      thinking: "folded",
      shell: "open",
      tools: "folded",
    });
    expect(statesFromPrefs({ thinking: "open" }).thinking).toBe("open");
  });
});

describe("wheel units", () => {
  it("converts lines and pages to CSS px", () => {
    expect(wheelDeltaPx({ deltaY: 3, deltaMode: 0 }, 400)).toBe(3);
    expect(wheelDeltaPx({ deltaY: 3, deltaMode: 1 }, 400)).toBe(48);
    expect(wheelDeltaPx({ deltaY: 1, deltaMode: 2 }, 400)).toBe(400);
  });
});

describe("divider drag", () => {
  it("dragging up grows the strip by whole rows and clamps", () => {
    expect(dragStripRows(11, -34, 17, 6, 15)).toBe(13);
    expect(dragStripRows(11, 34, 17, 6, 15)).toBe(9);
    expect(dragStripRows(11, -999, 17, 6, 15)).toBe(15);
    expect(dragStripRows(11, 999, 17, 6, 15)).toBe(6);
    expect(dragStripRows(11, 40, 0, 6, 15)).toBe(11);
  });
});

describe("CVMIN footerKind honours the derived state", () => {
  const agent = (state?: "working" | "stalled" | "waiting" | "cold" | "finished" | "presumed_ended") => ({
    holder: "agent" as const,
    since_unix: 1_700_000_010,
    blocked: false,
    ...(state ? { state } : {}),
  });
  it("working only for the working state (or an absent state)", () => {
    expect(footerKind(agent("working"), GEN)).toBe("working");
    expect(footerKind(agent(), GEN)).toBe("working");
  });
  it("stalled is its own kind", () => {
    expect(footerKind(agent("stalled"), GEN)).toBe("stalled");
  });
  it("presumed_ended falls through to the idle capture-freshness line", () => {
    expect(footerKind(agent("presumed_ended"), GEN)).toBe("idle");
  });
  it("blocked still wins over a stalled state", () => {
    expect(footerKind({ ...agent("stalled"), blocked: true }, GEN)).toBe("blocked");
  });
});

describe("chipCount", () => {
  it("shows a count up to 99 and caps larger ones at 99+", () => {
    expect(chipCount(0)).toBe("0");
    expect(chipCount(99)).toBe("99");
    expect(chipCount(100)).toBe("99+");
    expect(chipCount(1234)).toBe("99+");
  });
});
