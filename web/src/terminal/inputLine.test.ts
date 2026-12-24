// The order of what one page types into one terminal: what waits, what is joined, what may pass, and what is
// not sent after a loss. Every request here is answered by hand.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DriveError } from "./phone/driveError";
import type { KeyName } from "./phone/keys";
import {
  DROPPED_TEXT,
  ENTER_LIMIT_MS,
  HUNG_TEXT,
  INPUT_LIMIT_MS,
  INTERRUPTED_TEXT,
  LOST_BEFORE_TEXT,
  addTypingSocket,
  inLine,
  keysInLine,
  lineBusy,
  lineEmptying,
  tellOnce,
  type Overtakes,
} from "./inputLine";

interface Sent {
  what: string;
  signal: AbortSignal;
  answer(): void;
  fail(e: unknown): void;
}
let sent: Sent[] = [];
const names = (): string[] => sent.map((s) => s.what);

const T = "term1";

beforeEach(() => {
  sent = [];
});
afterEach(() => {
  vi.useRealTimers();
  expect(lineBusy(T), "a test answers everything it sent").toBe(false);
});

async function flush(): Promise<void> {
  for (let i = 0; i < 30; i += 1) await Promise.resolve();
}

const send =
  (what: string) =>
  (signal: AbortSignal): Promise<void> =>
    new Promise<void>((resolve, reject) => {
      sent.push({ what, signal, answer: () => resolve(), fail: reject });
    });

/** What the caller is told: "sent", or the words of the error. */
const outcome = (p: Promise<unknown>): Promise<string> =>
  p.then(
    () => "sent",
    (e: unknown) => (e as Error).message,
  );

interface More {
  enter?: boolean;
  empties?: boolean;
  overtakes?: Overtakes;
  typed?: boolean;
}
const put = (what: string, more: More = {}, term = T): Promise<string> => outcome(inLine<void>(term, { send: send(what), ...more }));

const key = (name: KeyName, viewer: string | null = "v", overtakes?: Overtakes): Promise<string> =>
  outcome(keysInLine(T, viewer, [name], { overtakes, post: (keys, signal) => send(keys.join(" "))(signal) }));

/** Answer the requests one after the other until none is left. */
async function answerAll(): Promise<void> {
  for (let i = 0; i < sent.length; i += 1) {
    sent[i].answer();
    await flush();
  }
}

describe("the order", () => {
  it("one input waits for nothing: it is sent before anything was awaited", async () => {
    const tap = key("Tab");
    expect(names()).toEqual(["Tab"]);
    await answerAll();
    expect(await tap).toBe("sent");
  });

  it("a paste, an Enter and keys go one after the other, each after the answer to the one before", async () => {
    const all = [put("paste"), put("enter", { enter: true }), key("Down")];
    await flush();
    expect(names()).toEqual(["paste"]);
    sent[0].answer();
    await flush();
    expect(names()).toEqual(["paste", "enter"]);
    sent[1].answer();
    await flush();
    expect(names()).toEqual(["paste", "enter", "Down"]);
    sent[2].answer();
    expect(await Promise.all(all)).toEqual(["sent", "sent", "sent"]);
    await flush();
  });

  it("keys that wait together are one request; nothing joins behind an Esc, over a paste, or from another viewer", async () => {
    const all = [key("Up"), key("Down"), key("Down"), key("Esc"), key("Up"), put("paste"), key("Tab"), key("Tab", null)];
    await answerAll();
    expect(names()).toEqual(["Up", "Down Down Esc", "Up", "paste", "Tab", "Tab"]);
    expect(await Promise.all(all)).toEqual(all.map(() => "sent"));
  });

  it("a request never names more keys than the daemon takes", async () => {
    const all = Array.from({ length: 40 }, () => key("Down"));
    await answerAll();
    expect(sent.map((s) => s.what.split(" ").length)).toEqual([1, 32, 7]);
    await Promise.all(all);
  });

  it("another terminal does not wait", async () => {
    const here = put("here");
    const there = put("there", {}, "term2");
    expect(names()).toEqual(["here", "there"]);
    await answerAll();
    expect(await Promise.all([here, there])).toEqual(["sent", "sent"]);
  });
});

describe("after a loss", () => {
  it("an Enter behind a lost paste is not sent, and the next input starts afresh", async () => {
    const paste = put("paste");
    const enter = put("enter", { enter: true });
    const down = key("Down");
    sent[0].fail(new DriveError(503, null, "runner down"));
    // What a caller sends as soon as it hears of the loss is a new input.
    expect(await paste).toBe("runner down");
    const next = key("Up");
    expect(await Promise.all([enter, down])).toEqual([LOST_BEFORE_TEXT, LOST_BEFORE_TEXT]);
    expect(names()).toEqual(["paste", "Up"]);
    sent[1].answer();
    expect(await next).toBe("sent");
    await flush();
  });

  it("an answer that says no holds back the rest too, while its own caller gets the answer", async () => {
    const refused = inLine<{ entered: boolean }>(T, { send: async () => ({ entered: false }), took: (r) => r.entered });
    const down = key("Down");
    expect(await refused).toEqual({ entered: false });
    expect(await down).toBe(LOST_BEFORE_TEXT);
    expect(names()).toEqual([]);
    await flush();
  });

  it("the inputs that were dropped share one error, so one message is enough", async () => {
    const lost = put("paste");
    const errors: unknown[] = [];
    const more = ["a", "b"].map((what) => inLine<void>(T, { send: send(what) }).catch((e: unknown) => void errors.push(e)));
    sent[0].fail(new Error("offline"));
    await lost;
    await Promise.all(more);
    expect(errors).toHaveLength(2);
    expect(errors.map((e) => tellOnce(e))).toEqual([true, false]);
    await flush();
  });

  it.each([
    ["a paste", false, INPUT_LIMIT_MS],
    ["an Enter", true, ENTER_LIMIT_MS],
  ] as const)("%s without an answer is given up and what waits for it is not sent", async (_what, enter, limit) => {
    vi.useFakeTimers();
    const hangs = put("hangs", { enter });
    const down = key("Down");
    await vi.advanceTimersByTimeAsync(limit - 1);
    expect(sent[0].signal.aborted).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    expect(sent[0].signal.aborted).toBe(true);
    expect(await Promise.all([hangs, down])).toEqual([HUNG_TEXT, LOST_BEFORE_TEXT]);
    expect(names()).toEqual(["hangs"]);
    await flush();
  });
});

describe("interrupts", () => {
  it("Ctrl-C goes at once and takes what waits off the line; what comes later waits for both", async () => {
    const paste = put("paste");
    const down = key("Down");
    const stop = key("C-c", "v", "all");
    expect(names()).toEqual(["paste", "C-c"]);
    expect(await down).toBe(INTERRUPTED_TEXT);
    const up = key("Up");
    sent[1].answer();
    await flush();
    expect(names()).toEqual(["paste", "C-c"]);
    sent[0].answer();
    await flush();
    expect(names()).toEqual(["paste", "C-c", "Up"]);
    sent[2].answer();
    expect(await Promise.all([paste, stop, up])).toEqual(["sent", "sent", "sent"]);
    await flush();
  });

  it("Esc passes an Enter that the runner holds, and nothing else", async () => {
    const enter = put("enter", { enter: true });
    const esc = key("Esc", "v", "enter");
    expect(names()).toEqual(["enter", "Esc"]);
    await answerAll();
    expect(await Promise.all([enter, esc])).toEqual(["sent", "sent"]);

    sent = [];
    const paste = put("paste");
    const late = key("Esc", "v", "enter");
    await flush();
    expect(names()).toEqual(["paste"]);
    await answerAll();
    expect(await Promise.all([paste, late])).toEqual(["sent", "sent"]);
  });
});

describe("with a WebSocket that types too", () => {
  it("an interrupt also stops an input whose turn has come but which was not sent yet; what follows is new", async () => {
    let arrived: (ok: boolean) => void = () => {};
    const forget = addTypingSocket(T, () => new Promise<boolean>((resolve) => (arrived = resolve)));
    const enter = put("enter", { enter: true });
    const stop = key("C-c", "v", "all");
    const up = key("Up");
    expect(names()).toEqual(["C-c"]);
    expect(await enter).toBe(INTERRUPTED_TEXT);
    // The pong of the Enter comes late: it is not sent after the interrupt.
    arrived(true);
    await flush();
    expect(names()).toEqual(["C-c"]);
    forget();
    await answerAll();
    expect(names()).toEqual(["C-c", "Up"]);
    expect(await Promise.all([stop, up])).toEqual(["sent", "sent"]);
    await flush();
  });

  it("a second Esc does not take back a first one that still waits for typed text", async () => {
    const enter = put("enter", { enter: true });
    let arrived: (ok: boolean) => void = () => {};
    const open = new Promise<boolean>((resolve) => (arrived = resolve));
    const forget = addTypingSocket(T, () => open);
    const both = [key("Esc", "v", "enter"), key("Esc", "v", "enter")];
    expect(names()).toEqual(["enter"]);
    arrived(true);
    await flush();
    expect(names()).toEqual(["enter", "Esc", "Esc"]);
    forget();
    await answerAll();
    expect(await Promise.all([enter, ...both])).toEqual(["sent", "sent", "sent"]);
    await flush();
  });

  it("a request goes only after what was typed has arrived; typed input and Ctrl-C do not ask", async () => {
    let arrived: (ok: boolean) => void = () => {};
    const asked = vi.fn(
      () =>
        new Promise<boolean>((resolve) => {
          arrived = resolve;
        }),
    );
    const forget = addTypingSocket(T, asked);
    const paste = put("paste");
    await flush();
    expect(names()).toEqual([]);
    arrived(true);
    await flush();
    expect(names()).toEqual(["paste"]);
    await answerAll();
    expect(await paste).toBe("sent");
    expect(asked).toHaveBeenCalledTimes(1);

    const direct = [put("typed", { typed: true }), key("C-c", "v", "all")];
    expect(names()).toEqual(["paste", "typed", "C-c"]);
    await answerAll();
    await Promise.all(direct);
    expect(asked).toHaveBeenCalledTimes(1);
    forget();
  });

  it("nothing in doubt costs nothing, and a connection that cannot say stops the request", async () => {
    let answer: Promise<boolean> | null = null;
    const forget = addTypingSocket(T, () => answer);
    const first = put("first");
    expect(names()).toEqual(["first"]);
    await answerAll();
    expect(await first).toBe("sent");

    answer = Promise.resolve(false);
    expect(await put("second")).toBe(DROPPED_TEXT);
    await flush();
    expect(names()).toEqual(["first"]);

    forget();
    const third = put("third");
    expect(names()).toEqual(["first", "third"]);
    sent[1].answer();
    expect(await third).toBe("sent");
    await flush();
  });
});

it("an Enter counts as pressed for the guard while it is still on its way", async () => {
  const paste = put("paste");
  expect(lineEmptying(T)).toBe(false);
  const enter = put("enter", { enter: true, empties: true });
  expect(lineEmptying(T)).toBe(true);
  await answerAll();
  await Promise.all([paste, enter]);
  expect(lineEmptying(T)).toBe(false);
});
