// What the person does goes in order, one request at a time, and never twice.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TermBrowserDone } from "../../api/generated/TermBrowserDone";
import type { TermBrowserInput } from "../../api/generated/TermBrowserInput";
import { DriveError } from "../phone/driveError";
import { AGAIN_MS, DROPPED_WORDS, InputQueue, LOST_WORDS, MAX_EVENTS, cutText, type InputNews } from "./inputQueue";
import { mkStatus } from "./testKit";

let bodies: TermBrowserInput[];
let answers: { ok: (over?: Partial<TermBrowserDone>) => void; no: (e: unknown) => void }[];
let news: InputNews[];
let q: InputQueue;

beforeEach(() => {
  vi.useFakeTimers();
  bodies = [];
  answers = [];
  news = [];
  q = new InputQueue("hold1", {
    send: (body) => {
      bodies.push(structuredClone(body));
      return new Promise((resolve, reject) => {
        answers.push({ ok: (over) => resolve({ seq: body.seq, done: body.events.length, status: mkStatus(), ...over }), no: reject });
      });
    },
    tell: (n) => news.push(n),
  });
});
afterEach(() => vi.useRealTimers());

const settle = (): Promise<void> => vi.advanceTimersByTimeAsync(0).then(() => undefined);
const text = (t: string) => ({ kind: "text", text: t }) as const;
const tap = { kind: "tap", x: 1, y: 2 } as const;
const wheel = (dy: number) => ({ kind: "wheel", x: 5, y: 5, dx: 0, dy }) as const;
const refusal = (code: string): DriveError => new DriveError(409, `urn:kb:errors:terminal-${code}`, `said ${code}`);

describe("the queue", () => {
  it("one at a time; meanwhile letters become one text and wheel steps are added up", async () => {
    q.add(1, [tap]);
    q.add(1, [text("a")]);
    q.add(1, [text("b")]);
    q.add(1, [wheel(3000)]);
    q.add(1, [wheel(3000)]);
    expect(bodies).toEqual([{ hold: "hold1", seq: 1, page: 1, events: [tap] }]);
    answers[0]!.ok();
    await settle();
    expect(bodies[1]).toEqual({ hold: "hold1", seq: 2, page: 1, events: [text("ab"), wheel(4000)] });
  });

  it("a batch is of one page and within the limits", async () => {
    q.add(1, [tap]);
    q.add(1, Array.from({ length: MAX_EVENTS + 1 }, () => tap));
    q.add(2, [tap]);
    for (let i = 0; i < 4; i += 1) {
      answers[i]?.ok();
      await settle();
    }
    expect(bodies.map((b) => [b.page, b.events.length])).toEqual([[1, 1], [1, MAX_EVENTS], [1, 1], [2, 1]]);
  });

  it("a long text is cut between characters", () => {
    expect(cutText("aé👍", 3)).toEqual(["aé", "👍"]);
    expect(cutText("abc", 3)).toEqual(["abc", ""]);
  });

  it("a lost answer: the same batch again, with the same number", async () => {
    q.add(1, [text("x")]);
    answers[0]!.no(new TypeError("no connection"));
    await vi.advanceTimersByTimeAsync(AGAIN_MS[0]!);
    expect(bodies[1]).toEqual(bodies[0]);
    answers[1]!.no(new DriveError(503, "urn:kb:errors:terminal-browser-no-answer", "no"));
    await vi.advanceTimersByTimeAsync(AGAIN_MS[1]!);
    expect(bodies[2]).toEqual(bodies[0]);
    answers[2]!.ok();
    await settle();
    expect(news.map((n) => n.kind)).toEqual(["done"]);
  });

  it("gives up in the end, says so, and goes on with the next number", async () => {
    q.add(1, [text("x")]);
    for (let i = 0; i <= AGAIN_MS.length; i += 1) {
      answers[i]!.no(new TypeError("no connection"));
      await vi.advanceTimersByTimeAsync(AGAIN_MS[i] ?? 0);
    }
    expect(news).toEqual([{ kind: "say", words: LOST_WORDS }]);
    q.add(1, [text("y")]);
    expect(bodies[bodies.length - 1]).toMatchObject({ seq: 2, events: [text("y")] });
  });

  it("another page came up: what waited is dropped, and the next number goes on", async () => {
    q.add(1, [tap]);
    q.add(1, [text("secret")]);
    answers[0]!.no(refusal("browser-page-changed"));
    await settle();
    expect(bodies).toHaveLength(1);
    expect(news).toEqual([{ kind: "say", words: "said browser-page-changed" }]);
    q.add(2, [tap]);
    expect(bodies[1]).toMatchObject({ seq: 2, page: 2 });
    answers[1]!.ok({ done: 0 });
    await settle();
    expect(news[news.length - 1]).toEqual({ kind: "say", words: DROPPED_WORDS });
  });

  it("not driving any more: it is over, and nothing goes after it", async () => {
    q.add(1, [tap]);
    q.add(1, [text("x")]);
    answers[0]!.no(refusal("browser-not-driving"));
    await settle();
    expect(news).toEqual([{ kind: "over", words: "said browser-not-driving" }]);
    q.add(1, [tap]);
    await q.whenSent();
    expect(bodies).toHaveLength(1);
  });

  it("out of order twice in a row ends the hold instead of going on for ever", async () => {
    for (let i = 0; i < 2; i += 1) {
      q.add(1, [tap]);
      answers[i]!.no(refusal("browser-out-of-order"));
      await settle();
    }
    expect(news.map((n) => n.kind)).toEqual(["say", "over"]);
  });

  it("whenSent waits for all of it", async () => {
    let sent = false;
    q.add(1, [tap]);
    q.add(1, [text("x")]);
    void q.whenSent().then(() => (sent = true));
    answers[0]!.ok();
    await settle();
    expect(sent).toBe(false);
    answers[1]!.ok();
    await settle();
    expect(sent).toBe(true);
  });
});
