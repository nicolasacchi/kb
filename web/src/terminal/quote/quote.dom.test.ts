// @vitest-environment jsdom
// QUOTE - the one door: where a quote goes, in one paste without Enter, and what is said when it does not go.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetToasts, peekToasts } from "../../lib/toast";
import { rigFetch, type FetchRig } from "../phone/driveTestkit";
import { NO_PROMPT, putOnPrompt, quoteOnPrompt } from "./quote";
import { tellQuotePlace, type QuotePlace } from "./quotePlace";
import { ONE_LINE_ONLY, TOO_LONG_FOR_MESSAGE } from "./quoteText";

const T = "abcd1234";
let rig: FetchRig;
let ends: Array<() => void>;
const says = (): string[] => peekToasts().map((t) => t.msg);
const place = (part: Partial<QuotePlace>): void => void ends.push(tellQuotePlace(T, part));
const texts = (): unknown[] => rig.calls.map((c) => c.json?.text);

/** Every answer that is due: reading one takes a few turns of the event loop. */
async function rest(): Promise<void> {
  for (let i = 0; i < 20; i += 1) await new Promise((r) => setTimeout(r, 0));
}

beforeEach(() => {
  rig = rigFetch();
  ends = [];
  __resetToasts();
});
afterEach(() => {
  for (const end of ends) end();
  __resetToasts();
  vi.unstubAllGlobals();
});

describe.each(["claude", "omp"])("on the prompt of %s", (harness) => {
  it("one paste without Enter; the selection goes before the keyboard moves", async () => {
    const order: string[] = [];
    place({ rowHasText: () => false, brackets: () => true, viewer: () => "ws-1", focus: () => void order.push("focus"), wrote: (t) => void order.push(t) });
    expect(quoteOnPrompt(T, harness, "use the cache", () => void order.push("cleared"))).toBe(true);
    expect(order).toEqual(["cleared", "focus"]);
    await rest();
    expect(rig.calls.map((c) => [c.url, c.json])).toEqual([[`/api/terms/${T}/paste`, { text: '"use the cache" ', viewer: "ws-1" }]]);
    expect(order).toEqual(["cleared", "focus", '"use the cache" ']);
    expect(says()).toEqual([]);
  });

  it("a second quote is behind the first, also before the screen shows that one; the same one is not doubled", async () => {
    place({ rowHasText: () => false, brackets: () => true });
    quoteOnPrompt(T, harness, "one");
    quoteOnPrompt(T, harness, "one");
    quoteOnPrompt(T, harness, "two");
    await rest();
    expect(texts()).toEqual(['"one" ', '\n"two" ']);
  });

  it("text on the cursor's row: the quote begins on a new line", async () => {
    place({ rowHasText: () => true, brackets: () => true });
    quoteOnPrompt(T, harness, "one");
    await rest();
    expect(texts()).toEqual(['\n"one" ']);
  });

  it("a refused paste says so and can be tried again", async () => {
    place({ rowHasText: () => false, brackets: () => true });
    rig.reply(409, { detail: "The terminal is busy" });
    quoteOnPrompt(T, harness, "one");
    await rest();
    expect(says()).toEqual(["The quote is not on the prompt: The terminal is busy"]);
    peekToasts()[0].action!.onClick();
    await rest();
    expect(texts()).toEqual(['"one" ', '"one" ']);
  });

  it("the open message field takes it instead, and nothing is posted", async () => {
    const quote = vi.fn();
    place({ rowHasText: () => false, brackets: () => true });
    place({ field: () => ({ quote }) });
    expect(quoteOnPrompt(T, harness, "a\nb")).toBe(true);
    await rest();
    expect(quote.mock.calls).toEqual([["> a\n> b\n\n", false]]);
    expect(rig.calls).toEqual([]);
  });
});

it("a long quote for omp goes in two pastes, one behind the other", async () => {
  place({ rowHasText: () => false, brackets: () => true });
  quoteOnPrompt(T, "omp", Array.from({ length: 95 }, (_, i) => `l${i}`).join("\n"));
  await rest();
  expect(texts().map((t) => String(t).split("\n").filter((l) => l !== "").length)).toEqual([90, 5]);
});

it("a message takes one paste only: a longer quote for omp is refused", () => {
  const quote = vi.fn();
  place({ field: () => ({ quote }), brackets: () => true });
  const cleared = vi.fn();
  expect(quoteOnPrompt(T, "omp", "x\n".repeat(95), cleared)).toBe(false);
  expect(quote).not.toHaveBeenCalled();
  expect(cleared).not.toHaveBeenCalled();
  expect(says()).toEqual([TOO_LONG_FOR_MESSAGE]);
});

it("in the message for a shell a quote stays on the line: a line break would run what stands before it", () => {
  const quote = vi.fn();
  place({ field: () => ({ quote }), brackets: () => true });
  expect(quoteOnPrompt(T, "shell", "one\ntwo")).toBe(true);
  expect(quote.mock.calls).toEqual([['"one two" ', true]]);
});

it("a shell never gets several lines; without a place nothing is written", async () => {
  expect(quoteOnPrompt(T, "claude", "one")).toBe(false);
  expect(says()).toEqual([NO_PROMPT]);
  __resetToasts();
  place({ rowHasText: () => false, brackets: () => true });
  expect(quoteOnPrompt(T, "shell", 'a\n"b"')).toBe(false);
  await rest();
  expect(says()).toEqual([ONE_LINE_ONLY]);
  expect(rig.calls).toEqual([]);
});

describe.each(["claude", "omp"])("a message put back on the prompt of %s (WAYS-BUTTON)", (harness) => {
  it("arrives with all its lines in one paste and is not sent", async () => {
    place({ rowHasText: () => false, brackets: () => true, viewer: () => "ws-1" });
    expect(putOnPrompt(T, harness, "Make it blue\n\nand wide")).toBe(true);
    await rest();
    expect(rig.calls.map((c) => [c.url, c.json])).toEqual([[`/api/terms/${T}/paste`, { text: "Make it blue\n\nand wide", viewer: "ws-1" }]]);
  });

  it("goes into the open message field, and a refused paste is named a message", async () => {
    const quote = vi.fn();
    const end = tellQuotePlace(T, { field: () => ({ quote }), brackets: () => true });
    expect(putOnPrompt(T, harness, "a\nb")).toBe(true);
    expect(quote.mock.calls).toEqual([["a\nb", false]]);
    end();
    place({ rowHasText: () => false, brackets: () => true });
    rig.reply(409, { detail: "The terminal is busy" });
    putOnPrompt(T, harness, "a\nb");
    await rest();
    expect(says()).toEqual(["The message is not on the prompt: The terminal is busy"]);
  });
});
