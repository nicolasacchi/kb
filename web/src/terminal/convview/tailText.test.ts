import { describe, expect, it } from "vitest";
import { captureFailureText, freshnessText } from "../rail/conversationRows";
import type { TailResult, TailTurnWire } from "../../api/convTail";
import { gapLine, liveNow, liveNowText, liveText, runningTool, spanText, tailFooterText } from "./tailText";

const NOW = 1_700_000_100_000;

type Items = TailTurnWire["items"];
const call = (name: string, done: boolean): Items[number] => ({
  item: "ToolCall",
  name,
  kind: "shell",
  headline: "x",
  input_view: { kind: "Small", pretty: "" },
  result: done ? { preview: "ok", is_error: false, raw: "ok" } : null,
  unpaired: !done,
  path_for_link: null,
});
const says: Items[number] = { item: "Prose", text: "I look" };
const turn = (items: Items, over: Partial<TailTurnWire> = {}): TailTurnWire => ({
  id: "t-1",
  ordinal: 0,
  role: "assistant",
  ts: null,
  sidechain: false,
  agent_id: null,
  raw_lines: [],
  items,
  provisional: true,
  stable: true,
  ...over,
});
const answer = (over: Partial<TailResult> = {}): TailResult => ({
  available: true,
  sessionId: "s",
  turns: [turn([says])],
  captureNewestTurnId: null,
  nextFrom: 0,
  size: 0,
  gap: false,
  asOfUnix: 1_000,
  requestedAfter: null,
  lastEntryUnix: 976,
  lastAnswerUnix: 950,
  ...over,
});

describe("what a working agent does now", () => {
  it("writes since the newest entry, or since the prompt when that is newer", () => {
    expect(liveNow(answer(), undefined, 900, NOW)).toEqual({ what: "Writing", secs: 24 });
    expect(liveNow(answer(), undefined, 995, NOW)).toEqual({ what: "Writing", secs: 5 });
    expect(liveNow(answer(), { secs: 7, blocks: [], cut: false }, 900, NOW)).toEqual({ what: "Writing", secs: 7 });
  });

  it("runs the tool that has no result, since the agent called it", () => {
    const running = answer({ turns: [turn([says, call("Read", true), call("Bash", false)])] });
    expect(liveNow(running, undefined, 999, NOW)).toEqual({ what: "Running Bash", secs: 50 });
    expect(runningTool([turn([call("Read", false), call("Bash", false)])])).toBe("2 tools");
    // It went on without the result, the turn is over, or the operator speaks.
    expect(runningTool([turn([call("Bash", false), says])])).toBeNull();
    expect(runningTool([turn([call("Bash", false)], { provisional: false })])).toBeNull();
    expect(runningTool([])).toBeNull();
  });

  it("counts from the prompt before there is a transcript, and says nothing it cannot know", () => {
    const none = { ...answer(), available: false, reason: "not-found" as const };
    expect(liveNow(none, undefined, NOW / 1000 - 12, NOW)).toEqual({ what: "Writing", secs: 12 });
    expect(liveNow({ ...none, reason: "unbound" }, undefined, 1, NOW)).toBeNull();
    // A daemon that sends no times.
    const { lastEntryUnix: _e, lastAnswerUnix: _a, ...old } = answer();
    expect(liveNow(old, undefined, 900, NOW)).toBeNull();
    expect(liveNow(undefined, undefined, 900, NOW)).toBeNull();
  });

  it("goes on counting after the answer came, in the largest two units", () => {
    const now = { what: "Writing", secs: 24 };
    expect(liveNowText(now, NOW, NOW)).toBe("Writing for 24 s");
    expect(liveNowText(now, NOW, NOW + 41_500)).toBe("Writing for 1 min 5 s");
    expect(liveNowText({ what: "Running Bash", secs: -3 }, NOW, NOW - 9_000)).toBe("Running Bash for 0 s");
    expect(spanText(7_380)).toBe("2 h 3 min");
  });
});

describe("tail footer", () => {
  it("says Live alone within two seconds, then seconds, then minutes behind", () => {
    expect(liveText(1_700_000_100, NOW)).toBe("Live");
    expect(liveText(1_700_000_099, NOW)).toBe("Live");
    expect(liveText(1_700_000_095, NOW)).toBe("Live - 5 s behind");
    expect(liveText(1_700_000_000, NOW)).toBe("Live - 1 min behind");
    expect(liveText(1_700_000_200, NOW)).toBe("Live");
  });

  it("working with the tail answered reads live; the idle capture text is untouched", () => {
    const idle = freshnessText("1699999000-5", NOW);
    expect(tailFooterText("working", "In progress", { asOfUnix: 1_700_000_097 }, true, NOW)).toBe("Live - 3 s behind");
    expect(tailFooterText("idle", idle, { asOfUnix: 1_700_000_097 }, false, NOW)).toBe(idle);
    expect(tailFooterText("stale", idle, { asOfUnix: 1_700_000_097 }, false, NOW)).toBe(idle);
  });

  it("a refused capture keeps its text and adds that the live tail is on", () => {
    const refused = captureFailureText({ state: "refused", reason: "over_cap" }, "1699999000-5", NOW);
    expect(tailFooterText("capture-refused", refused, { asOfUnix: 1 }, true, NOW)).toBe(`${refused}. Live tail on`);
    expect(tailFooterText("capture-refused", refused, { asOfUnix: 1 }, false, NOW)).toBe(refused);
  });

  it("an unavailable tail leaves every text byte for byte", () => {
    for (const kind of ["working", "idle", "stale", "stalled", "blocked", "capture-refused"] as const) {
      expect(tailFooterText(kind, "base text", null, true, NOW)).toBe("base text");
    }
  });

  it("stalled and blocked keep their own words even with the tail on", () => {
    expect(tailFooterText("stalled", "stalled? x", { asOfUnix: 1 }, true, NOW)).toBe("stalled? x");
    expect(tailFooterText("blocked", "Claude is waiting", { asOfUnix: 1 }, true, NOW)).toBe("Claude is waiting");
  });

  it("the gap line names a count only when it has one", () => {
    expect(gapLine(3)).toBe("At least 3 newer turns not shown until the next capture");
    expect(gapLine(1)).toBe("At least 1 newer turn not shown until the next capture");
    expect(gapLine(0)).toBe("Newer turns are not shown until the next capture");
  });
});
