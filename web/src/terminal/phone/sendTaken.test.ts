// Which sent messages are reported as not taken.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TAKEN_WAIT_MS, forgetSent, notTaken, watchSent, type TurnFacts } from "./sendTaken";

const TERM = "abcd1234";
const row = (over: Partial<TurnFacts> = {}): TurnFacts => ({ session_id: "s1", state: "waiting", blocked: false, since_unix: 100, ...over });

function rig(harness: string, text = "run the tests", before: TurnFacts | undefined = row()) {
  let now: TurnFacts | undefined = before;
  const listeners = new Set<() => void>();
  const say = vi.fn();
  const unsay = vi.fn();
  watchSent(TERM, {
    harness,
    text,
    before,
    row: () => now,
    listen: (changed) => {
      listeners.add(changed);
      return () => void listeners.delete(changed);
    },
    say,
    unsay,
  });
  const becomes = (next: TurnFacts | undefined): void => {
    now = next;
    for (const l of [...listeners]) l();
  };
  return { say, unsay, becomes, listeners };
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  forgetSent(TERM);
  vi.useRealTimers();
});

describe.each([
  ["claude", "Claude"],
  ["omp", "omp"],
])("a message sent to %s", (harness, name) => {
  it("idle before and no turn within the time: says so, and takes it back when the turn starts", () => {
    const r = rig(harness);
    vi.advanceTimersByTime(TAKEN_WAIT_MS - 1);
    expect(r.say).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(r.say).toHaveBeenCalledExactlyOnceWith(`${name} did not take the message yet. Show the terminal.`);
    expect(r.unsay).not.toHaveBeenCalled();
    r.becomes(row({ state: "working", since_unix: 110 }));
    expect(r.unsay).toHaveBeenCalledTimes(1);
    expect(r.listeners.size).toBe(0);
  });

  it.each([
    ["a turn", row({ state: "working", since_unix: 101 })],
    ["a question", row({ blocked: true })],
    ["a turn that is over already", row({ since_unix: 103 })],
    ["the session gone", undefined],
    ["another session", row({ session_id: "s2" })],
  ])("%s within the time says nothing", (_what, next) => {
    const r = rig(harness);
    r.becomes(next);
    vi.advanceTimersByTime(TAKEN_WAIT_MS * 2);
    expect(r.say).not.toHaveBeenCalled();
    expect(r.listeners.size).toBe(0);
  });

  it.each([
    ["worked already", row({ state: "working" })],
    ["was stalled in a turn", row({ state: "stalled" })],
    ["asked", row({ blocked: true })],
    ["was not known", undefined],
  ])("an agent that %s is not watched", (_what, before) => {
    // `undefined` would take the default of `rig`.
    const say = vi.fn();
    watchSent(TERM, { harness, text: "go on", before, row: () => before, listen: () => () => {}, say, unsay: vi.fn() });
    vi.advanceTimersByTime(TAKEN_WAIT_MS * 2);
    expect(say).not.toHaveBeenCalled();
  });

  it.each(["/compact", "  /model", "!ls"])("%s starts no turn and is not watched", (text) => {
    const r = rig(harness, text);
    vi.advanceTimersByTime(TAKEN_WAIT_MS * 2);
    expect(r.say).not.toHaveBeenCalled();
  });

  it("the next message ends the watch of the one before, and takes its sentence back", () => {
    const r = rig(harness);
    vi.advanceTimersByTime(TAKEN_WAIT_MS);
    forgetSent(TERM);
    expect(r.unsay).toHaveBeenCalledTimes(1);
    expect(notTaken(harness).startsWith(name)).toBe(true);
  });
});
