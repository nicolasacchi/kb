import { describe, expect, it } from "vitest";
import type { LiveStatusRow } from "../api/sessions";
import {
  activeSnoozes,
  canSnooze,
  isSnoozed,
  makeSnooze,
  nextMorning,
  presetUntil,
  SNOOZE_CHANGE_CAP_MS,
  snoozeBaseline,
  snoozeLabel,
} from "./snooze";

function row(o: Partial<LiveStatusRow> = {}): LiveStatusRow {
  return {
    session_id: "s1",
    harness: "claude",
    holder: "agent",
    state: "working",
    source: "hook",
    confidence: "observed",
    since_unix: 1_800_000_000,
    since_secs: 0,
    resume: "claude -r s1",
    blocked: true,
    blocked_since_unix: 1_800_000_000,
    request: { kind: "permission", tool: "Bash", summary: "run ls" },
    ...o,
  } as LiveStatusRow;
}

const T0 = new Date(2026, 5, 10, 12, 0, 0).getTime();

describe("snooze wake rules", () => {
  it("wakes by time: snoozed before the deadline, awake at and after it", () => {
    const r = row();
    const e = makeSnooze(r, "15m", T0);
    expect(e.wake).toBe("time");
    expect(isSnoozed(e, r, T0 + 14 * 60_000)).toBe(true);
    expect(isSnoozed(e, r, T0 + 15 * 60_000)).toBe(false);
    expect(isSnoozed(e, r, T0 + 3_600_000)).toBe(false);
  });

  it("wakes by state change: working-blocked then waiting is a different view", () => {
    const e = makeSnooze(row(), "1h", T0);
    expect(isSnoozed(e, row({ blocked: false, state: "waiting", holder: "human" }), T0 + 1000)).toBe(false);
  });

  it("a new blocked request wakes a 1 h snooze: changed question, tool, summary or blocked_since", () => {
    const r = row();
    const e = makeSnooze(r, "1h", T0);
    expect(isSnoozed(e, row(), T0 + 1000)).toBe(true);
    expect(isSnoozed(e, row({ request: { kind: "permission", tool: "Edit", summary: "run ls" } }), T0 + 1000)).toBe(false);
    expect(isSnoozed(e, row({ request: { kind: "question", question: "which?" } }), T0 + 1000)).toBe(false);
    expect(isSnoozed(e, row({ blocked_since_unix: 1_800_000_500 }), T0 + 1000)).toBe(false);
  });

  it("silence escalation (waiting to cold, working to stalled) is the same view and never wakes", () => {
    const w = row({ blocked: false, state: "waiting", holder: "human", request: undefined, blocked_since_unix: undefined });
    const e = makeSnooze(w, "1h", T0);
    expect(isSnoozed(e, { ...w, state: "cold" }, T0 + 1000)).toBe(true);
    const b = row();
    const eb = makeSnooze(b, "1h", T0);
    expect(isSnoozed(eb, { ...b, state: "stalled" }, T0 + 1000)).toBe(true);
  });

  it("a change-only snooze has no deadline but the 7 day cap; an absent row is never snoozed", () => {
    const r = row();
    const e = makeSnooze(r, "change", T0);
    expect(e.until).toBeNull();
    expect(e.wake).toBe("change");
    expect(isSnoozed(e, r, T0 + SNOOZE_CHANGE_CAP_MS - 1)).toBe(true);
    expect(isSnoozed(e, r, T0 + SNOOZE_CHANGE_CAP_MS)).toBe(false);
    expect(isSnoozed(e, undefined, T0)).toBe(false);
  });

  it("the baseline ignores the elapsed clock and unrelated fields", () => {
    expect(snoozeBaseline(row())).toBe(snoozeBaseline(row({ since_secs: 99, last_line: "x", title: "t" })));
  });

  it("activeSnoozes keeps only entries whose row is present and unchanged", () => {
    const a = row({ session_id: "a" });
    const b = row({ session_id: "b" });
    const entries = [makeSnooze(a, "1h", T0), makeSnooze(b, "1h", T0), { ...makeSnooze(a, "1h", T0), sid: "gone" }];
    const live = activeSnoozes(entries, [a, { ...b, blocked_since_unix: 5 }], T0 + 1000);
    expect([...live.keys()]).toEqual(["a"]);
  });

  it("only a session waiting on the operator can be snoozed", () => {
    expect(canSnooze(row())).toBe(true);
    expect(canSnooze(row({ blocked: false, state: "waiting" }))).toBe(true);
    expect(canSnooze(row({ blocked: false, state: "cold" }))).toBe(true);
    expect(canSnooze(row({ blocked: false, state: "working" }))).toBe(false);
    expect(canSnooze(row({ blocked: false, state: "finished" }))).toBe(false);
    expect(canSnooze(row({ blocked: true, state: "presumed_ended" }))).toBe(false);
  });
});

describe("tomorrow morning", () => {
  it("after 08:00 it is 08:00 the next day; before 08:00 it is 08:00 today", () => {
    expect(nextMorning(new Date(2026, 5, 10, 9, 30).getTime())).toBe(new Date(2026, 5, 11, 8, 0).getTime());
    expect(nextMorning(new Date(2026, 5, 10, 7, 59).getTime())).toBe(new Date(2026, 5, 10, 8, 0).getTime());
    expect(nextMorning(new Date(2026, 5, 10, 8, 0).getTime())).toBe(new Date(2026, 5, 11, 8, 0).getTime());
  });

  it("is always a local 08:00 strictly in the future, across every day of a year (DST included)", () => {
    for (let day = 0; day < 366; day++) {
      for (const h of [0, 7, 8, 12, 23]) {
        const now = new Date(2026, 0, 1 + day, h, 30).getTime();
        const t = nextMorning(now);
        expect(t).toBeGreaterThan(now);
        const d = new Date(t);
        expect(d.getHours()).toBe(8);
        expect(d.getMinutes()).toBe(0);
        expect(t - now).toBeLessThanOrEqual(26 * 3_600_000);
      }
    }
  });

  it("presets map to the documented instants", () => {
    expect(presetUntil("15m", T0)).toBe(T0 + 900_000);
    expect(presetUntil("1h", T0)).toBe(T0 + 3_600_000);
    expect(presetUntil("tomorrow", T0)).toBe(nextMorning(T0));
    expect(presetUntil("change", T0)).toBeNull();
  });
});

describe("snoozeLabel", () => {
  it("names the time, tomorrow, or the change", () => {
    const r = row();
    expect(snoozeLabel(makeSnooze(r, "15m", T0), T0)).toBe("snoozed until 12:15");
    expect(snoozeLabel(makeSnooze(r, "tomorrow", T0), T0)).toBe("snoozed until tomorrow 08:00");
    expect(snoozeLabel(makeSnooze(r, "change", T0), T0)).toBe("snoozed until it changes");
  });
});
