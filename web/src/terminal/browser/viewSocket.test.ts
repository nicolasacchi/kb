// The connection of a view: what each end of it means, and that a hidden page has none.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DriveError } from "../phone/driveError";
import { FakeWire, mkStatus } from "./testKit";
import { BACKOFF_MS, CROWDED_WORDS, SIZE_MS, ViewSocket, type Link } from "./viewSocket";

let wires: FakeWire[];
let links: Link[];
let looks: boolean[];
let ticket: () => Promise<string>;
let shown: number[];
let s: ViewSocket;
const settle = (ms = 0): Promise<void> => vi.advanceTimersByTimeAsync(ms).then(() => undefined);
const last = (): Link => links[links.length - 1]!;
const wire = (): FakeWire => wires[wires.length - 1]!;

function start(visible = true): void {
  s = new ViewSocket(
    {
      ticket: (_signal, look) => {
        looks.push(look);
        return ticket();
      },
      open: () => {
        wires.push(new FakeWire());
        return wire();
      },
      onLink: (l) => links.push(l),
      onNews: () => {},
      onPicture: async (p) => void shown.push(p.frame),
    },
    { w: 800, h: 600 },
    visible,
  );
}
async function open(): Promise<void> {
  await settle();
  wire().onopen?.();
}

beforeEach(() => {
  vi.useFakeTimers();
  wires = [];
  links = [];
  looks = [];
  shown = [];
  ticket = async () => "one-use";
});
afterEach(() => {
  s.end();
  vi.useRealTimers();
});

describe("the connection of a view", () => {
  it("says got for every picture, also for a kind it does not know", async () => {
    start();
    await open();
    wire().picture({ frame: 1 });
    wire().picture({ frame: 2, kind: 9 });
    await settle();
    expect(shown).toEqual([1]);
    expect(wire().sent).toEqual(expect.arrayContaining([{ t: "got", frame: 1 }, { t: "got", frame: 2 }]));
  });

  it("tells a new size at most twice a second, and an old one never again", async () => {
    start();
    await open();
    await settle(SIZE_MS);
    expect(wire().sent).toEqual([]);
    for (const w of [810, 820, 830]) s.setSize({ w, h: 600 });
    await settle(100);
    s.setSize({ w: 840, h: 600 });
    await settle(10);
    expect(wire().sent).toEqual([{ t: "size", w: 830, h: 600 }]);
    await settle(SIZE_MS);
    expect(wire().sent).toHaveLength(2);
  });

  it("the terminal ended: it stays, and does not connect again", async () => {
    start();
    await open();
    wire().onclose?.({ code: 1000 });
    await settle(60_000);
    expect(last()).toEqual({ kind: "ended" });
    expect(wires).toHaveLength(1);
  });

  it.each([1001, 1006, 1011, 1012, 1013])("code %i: it connects again with a new ticket", async (code) => {
    start();
    await open();
    wire().state(mkStatus());
    wire().onclose?.({ code });
    expect(last().kind).toBe("waiting");
    await settle(BACKOFF_MS[0]);
    await open();
    expect(wires).toHaveLength(2);
    expect(looks).toEqual([true, false]);
    expect(last()).toEqual({ kind: "open" });
  });

  it("a view that said something wrong shows an error", async () => {
    start();
    await open();
    wire().onclose?.({ code: 1008 });
    await settle(60_000);
    expect(last().kind).toBe("refused");
    expect(wires).toHaveLength(1);
  });

  it("each failure waits longer, and one that never opens says what it may be", async () => {
    start();
    await settle();
    wire().onclose?.({ code: 1006 });
    await settle(BACKOFF_MS[0]);
    wire().onclose?.({ code: 1006 });
    expect(last()).toEqual({ kind: "waiting", words: CROWDED_WORDS });
    await settle(BACKOFF_MS[1]! - 1);
    expect(wires).toHaveLength(2);
    await settle(1);
    expect(wires).toHaveLength(3);
    // It asks how the browser is before each of them.
    expect(looks).toEqual([true, true, true]);
  });

  it("no such terminal, a refusal, and a daemon in trouble are three things", async () => {
    ticket = async () => Promise.reject(new DriveError(404, "urn:kb:errors:terminal-not-found", "no such terminal"));
    start();
    await settle();
    expect(last()).toEqual({ kind: "ended" });
    ticket = async () => Promise.reject(new DriveError(409, "urn:kb:errors:terminal-runner-too-old", "Update it."));
    start();
    await settle();
    expect(last()).toEqual({ kind: "refused", words: "Update it." });
    ticket = async () => Promise.reject(new DriveError(404, "urn:kb:errors:terminal-browser-disabled", "Off."));
    start();
    await settle();
    expect(last()).toEqual({ kind: "refused", words: "Off." });
    ticket = async () => Promise.reject(new TypeError("offline"));
    start();
    await settle();
    expect(last().kind).toBe("waiting");
  });

  it("a hidden page has no connection; shown again, it connects at once", async () => {
    start(false);
    await settle(60_000);
    expect(wires).toHaveLength(0);
    s.setVisible(true);
    await open();
    s.setVisible(false);
    expect(wire().closed).toBe(true);
    await settle(60_000);
    expect(wires).toHaveLength(1);
    s.setVisible(true);
    await settle();
    expect(wires).toHaveLength(2);
  });
});
