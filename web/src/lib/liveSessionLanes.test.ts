import { describe, expect, it } from "vitest";
import { AGENTS_WAIT_SECS, awaitsAgents, blockedCount, isResuming, waitingCount } from "./liveSessionLanes";
import type { LiveStatusRow } from "../api/sessions";

const NOW = 1_800_000_000; // fixed unix-seconds instant

function row(overrides: Partial<LiveStatusRow> & Pick<LiveStatusRow, "session_id">): LiveStatusRow {
  return {
    harness: "claude",
    holder: "agent",
    state: "working",
    source: "hook",
    confidence: "observed",
    since_unix: NOW,
    since_secs: 0,
    resume: `claude -r ${overrides.session_id}`,
    blocked: false,
    ...overrides,
  };
}

const agents = { shell: 0, agent: 1, other: 0 } as LiveStatusRow["background"];
const shells = { shell: 2, agent: 0, other: 1 } as LiveStatusRow["background"];

describe("the two counts of the header chip", () => {
  it("count each state on the side that holds the ball", () => {
    const rows = [
      row({ session_id: "a", state: "working" }),
      row({ session_id: "b", state: "stalled" }),
      row({ session_id: "c", state: "waiting" }),
      row({ session_id: "d", state: "cold" }),
      row({ session_id: "e", state: "finished" }),
      row({ session_id: "f", state: "presumed_ended" }),
      row({ session_id: "g", state: "working", blocked: true }),
      row({ session_id: "h", state: "stalled", blocked: true }),
    ];
    expect(blockedCount(rows)).toBe(2);
    expect(waitingCount(rows)).toBe(2);
    expect(blockedCount([])).toBe(0);
    expect(waitingCount([])).toBe(0);
  });

  it("a blocked session that is presumed ended asks for nothing", () => {
    const rows = [row({ session_id: "a", state: "presumed_ended", blocked: true })];
    expect(blockedCount(rows)).toBe(0);
    expect(waitingCount(rows)).toBe(0);
  });

  it("a session that goes on by itself does not wait for the operator; one with only shells does", () => {
    expect(waitingCount([row({ session_id: "a", state: "waiting", background: agents })])).toBe(0);
    expect(waitingCount([row({ session_id: "a", state: "waiting", background: shells })])).toBe(1);
    // A cold one never resumes.
    expect(waitingCount([row({ session_id: "a", state: "cold", background: agents })])).toBe(1);
  });
});

describe("background agents", () => {
  it("isResuming asks for a waiting row with an agent at work", () => {
    expect(isResuming(row({ session_id: "a", state: "waiting", background: agents }))).toBe(true);
    expect(isResuming(row({ session_id: "a", state: "waiting", background: shells }))).toBe(false);
    expect(isResuming(row({ session_id: "a", state: "cold", background: agents }))).toBe(false);
    expect(isResuming(row({ session_id: "a", state: "waiting" }))).toBe(false);
  });

  it("awaitsAgents gives up after an hour", () => {
    const r = row({ session_id: "a", state: "waiting", background: agents });
    expect(awaitsAgents(r, NOW + AGENTS_WAIT_SECS - 1)).toBe(true);
    expect(awaitsAgents(r, NOW + AGENTS_WAIT_SECS)).toBe(false);
  });
});
