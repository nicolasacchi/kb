// @vitest-environment jsdom
// ATTACH - the one door: upload, write the reference, never Enter.

import { QueryClient } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LIVE_SESSIONS_KEY } from "../../lib/liveSessionsKey";
import { composeHere } from "../composeHere";
import { __resetToasts, peekToasts } from "../../lib/toast";
import type { TransportRequest, TransportResponse } from "../files/filesApi";
import { recentFor, resetRecent } from "../files/recentStore";
import { cancelUploads, removeUpload, resetUploads, setUploadTransport } from "../files/uploadRunner";
import { answered, ASKING, idle, INPUT_BOX, kindOf, okAnswer, until } from "./attach.testkit";
import { attachFiles, filesLabel, namePasted, tellPrompt, writeRefs, writtenSentence } from "./attach";

const T = "t1";
const file = (name: string, type = "text/plain"): File => new File(["body"], name, { type });
const png = (name = "p.png"): File => file(name, "image/png");
const nameOf = (r: TransportRequest): string => new URL(r.url, "http://x").searchParams.get("name") ?? "";
const says = (): string[] => peekToasts().map((t) => t.msg);

let pastes: Array<Record<string, unknown>>;
let refuse: Array<{ status: number; body: unknown }>;
let urls: string[];
/** What a read of the terminal's screen answers, and how many there were. */
let screen: unknown;
let reads: number;
/** What the daemon's rows say after that read; null: they cannot be read. */
let asksNow: boolean | null;

beforeEach(() => {
  pastes = [];
  refuse = [];
  urls = [];
  screen = ASKING;
  reads = 0;
  asksNow = true;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      if (url.endsWith("/read")) {
        reads += 1;
        return new Response(JSON.stringify(screen), { status: 200 });
      }
      if (url.endsWith("/live-status")) {
        const sessions = [{ session_id: "s1", harness: "claude", term: T, state: "working", blocked: asksNow }];
        return asksNow === null ? new Response("", { status: 503 }) : new Response(JSON.stringify({ sessions }), { status: 200 });
      }
      const no = refuse.shift();
      if (no) return new Response(JSON.stringify(no.body), { status: no.status });
      pastes.push(JSON.parse(init.body as string) as Record<string, unknown>);
      return new Response("{}", { status: 200 });
    }),
  );
  setUploadTransport(async (r) => {
    urls.push(r.url);
    return okAnswer(answered(nameOf(r), kindOf(nameOf(r))));
  });
});
afterEach(() => {
  resetUploads();
  resetRecent();
  setUploadTransport(undefined);
  __resetToasts();
  vi.unstubAllGlobals();
});

const texts = (): unknown[] => pastes.map((p) => p.text);

describe("attachFiles", () => {
  it("uploads, then writes the reference with the viewer and without Enter", async () => {
    const r = await attachFiles(T, [file("n.txt")], { harness: "claude", viewer: "ws-1" });
    expect(pastes).toEqual([{ text: "@/up/n.txt ", viewer: "ws-1" }]);
    expect(r.written.map((f) => f.name)).toEqual(["n.txt"]);
    expect(r).toMatchObject({ failed: 0 });
    expect(says()).toEqual([]);
  });

  it("every file is kept in kb, a pasted picture too", async () => {
    await attachFiles(T, [png(), file("n.txt")], { harness: "claude" });
    await attachFiles(T, [png("q.png")], { harness: "claude", index: true });
    expect(urls.map((u) => u.split("?")[1])).toEqual(["name=p.png", "name=n.txt", "name=q.png&index=1"]);
    expect(urls.every((u) => u.includes("/files?"))).toBe(true);
    expect(texts()).toEqual(["/up/p.png ", "@/up/n.txt ", "/up/q.png "]);
  });

  it("a second batch during the first is not refused: uploaded and written after it", async () => {
    const gates: Array<() => void> = [];
    setUploadTransport((r) => new Promise<TransportResponse>((res) => gates.push(() => res(okAnswer(answered(nameOf(r), kindOf(nameOf(r))))))));
    const a = attachFiles(T, [file("a.txt"), file("b.txt")], { harness: "claude" });
    const b = attachFiles(T, [file("c.txt")], { harness: "claude" });
    for (let i = 0; i < 3; i += 1) {
      await until(() => expect(gates).toHaveLength(i + 1));
      if (i === 1) expect(texts()).toEqual([]);
      gates[i]();
    }
    await Promise.all([a, b]);
    expect(texts()).toEqual(["@/up/a.txt @/up/b.txt ", "@/up/c.txt "]);
  });

  it("one failure of three writes the other two and names the one", async () => {
    setUploadTransport(async (r) =>
      nameOf(r) === "b.txt" ? { status: 400, statusText: "x", text: JSON.stringify({ detail: "bad name" }) } : okAnswer(answered(nameOf(r))),
    );
    const r = await attachFiles(T, [file("a.txt"), file("b.txt"), file("c.txt")], { harness: "claude" });
    expect(texts()).toEqual(["@/up/a.txt @/up/c.txt "]);
    expect(r).toMatchObject({ failed: 1 });
    expect(r.uploaded).toHaveLength(2);
    expect(says()).toEqual(["b.txt: bad name"]);
  });

  it("an empty file is refused by name with no request, and counts as failed", async () => {
    const r = await attachFiles(T, [new File([], "empty.log")], { harness: "claude" });
    expect(r).toEqual({ written: [], uploaded: [], failed: 1 });
    expect(says()).toEqual(["empty.log: That file is empty."]);
    expect(urls).toEqual([]);
  });

  it("a full upload area says the server's own sentence", async () => {
    setUploadTransport(async () => ({
      status: 413,
      statusText: "x",
      text: JSON.stringify({ type: "urn:kb:errors:terminal-upload-quota", detail: "It holds 256 files. End a terminal you do not need." }),
    }));
    await attachFiles(T, [file("a.txt")], { harness: "claude" });
    expect(says()).toEqual(["a.txt: Upload area is full. It holds 256 files. End a terminal you do not need."]);
    expect(pastes).toEqual([]);
  });

  it("a cancelled upload is not written, also when it lands late; what was up before it is", async () => {
    const gates: Array<() => void> = [];
    setUploadTransport((r) => new Promise<TransportResponse>((res) => gates.push(() => res(okAnswer(answered(nameOf(r)))))));
    const all = attachFiles(T, [file("a.txt"), file("b.txt"), file("c.txt")], { harness: "claude" });
    gates[0]();
    await until(() => expect(gates).toHaveLength(2));
    cancelUploads(T);
    const r = await all;
    gates[1]();
    await idle();
    expect(gates).toHaveLength(2);
    expect(texts()).toEqual(["@/up/a.txt "]);
    expect(r).toMatchObject({ failed: 0 });
    // The late one is on the disk all the same: Recent has it.
    expect(recentFor(T).map((f) => f.name)).toEqual(["b.txt", "a.txt"]);
  });

  it("a row taken off the list before the end change nothing", async () => {
    const gates: Array<() => void> = [];
    setUploadTransport((r) => new Promise<TransportResponse>((res) => gates.push(() => res(okAnswer(answered(nameOf(r)))))));
    const all = attachFiles(T, [file("a.txt"), file("b.txt")], { harness: "claude" });
    gates[0]();
    await until(() => expect(gates).toHaveLength(2));
    removeUpload(T, 1);
    gates[1]();
    await all;
    expect(texts()).toEqual(["@/up/a.txt @/up/b.txt "]);
  });

  it("text right before the cursor is kept apart, as it stands when the file is written", async () => {
    let touches = false;
    const end = tellPrompt(T, () => touches);
    const first = attachFiles(T, [file("a.txt")], { harness: "claude" });
    touches = true;
    await first;
    end();
    await attachFiles(T, [file("b.txt")], { harness: "claude" });
    expect(texts()).toEqual([" @/up/a.txt ", "@/up/b.txt "]);
  });

  it("a write that failed says why and offers Try again, which writes what is left", async () => {
    // The pictures go, the text file does not.
    const real = globalThis.fetch;
    let n = 0;
    vi.stubGlobal("fetch", (u: string, init: RequestInit) => {
      n += 1;
      if (n === 2) refuse.push({ status: 503, body: { detail: "the runner is away" } });
      return real(u, init);
    });
    const r = await attachFiles(T, [png(), file("n.txt")], { harness: "claude" });
    expect(texts()).toEqual(["/up/p.png "]);
    expect(r.written.map((f) => f.name)).toEqual(["p.png"]);
    expect(r.uploaded).toHaveLength(2);
    const t = peekToasts()[0];
    expect(t.msg).toBe("Uploaded, but not written on the prompt: the runner is away");
    expect(t.action?.label).toBe("Try again");
    expect(recentFor(T)).toHaveLength(2);
    t.action!.onClick();
    await until(() => expect(texts()).toEqual(["/up/p.png ", "@/up/n.txt "]));
    await until(() => expect(says().at(-1)).toBe("n.txt is on the prompt. Type your message, then send."));
  });

  it("a path with a control character is reported and never sent", async () => {
    setUploadTransport(async () => okAnswer({ ...answered("a.txt"), path: "/up/a\u001b.txt" }));
    const r = await attachFiles(T, [file("a.txt")], { harness: "claude" });
    expect(r.written).toEqual([]);
    expect(pastes).toEqual([]);
    expect(says()[0]).toMatch(/^a\.txt: .*control character/);
  });
});

describe("a conversation without its terminal", () => {
  it("nothing is written while the agent asks: the file waits in Recent", async () => {
    let why: string | null = null;
    const attached = vi.fn();
    const end = composeHere(T, { insert: vi.fn(), send: vi.fn(), openTerminal: vi.fn(), refuses: () => why, attached });
    try {
      const first = attachFiles(T, [file("a.txt")], { harness: "claude" });
      why = "The agent waits for your answer.";
      expect((await first).written).toEqual([]);
      expect(pastes).toEqual([]);
      expect(says()).toEqual(["Uploaded. The agent waits for your answer."]);
      expect(attached).not.toHaveBeenCalled();
      expect(recentFor(T)).toHaveLength(1);
      why = null;
      await attachFiles(T, [file("a.txt"), png()], { harness: "claude" });
      expect(texts()).toEqual(["/up/p.png ", "@/up/a.txt "]);
      expect(attached.mock.calls).toEqual([["2 files", 2]]);
    } finally {
      end();
    }
  });
});

describe.each(["claude", "omp"])("the terminal on show while %s asks", (harness) => {
  const liveRows = (blocked: boolean, term = T): QueryClient => {
    const qc = new QueryClient();
    qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "s1", harness, term, blocked }]);
    return qc;
  };
  const ask = (qc: QueryClient, blocked: boolean): void => {
    qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "s1", harness, term: T, blocked }]);
  };

  it("nothing is written; Try again writes once the answer is given", async () => {
    const qc = liveRows(true);
    const r = await attachFiles(T, [png(), file("n.txt")], { harness, qc });
    expect(r.written).toEqual([]);
    expect(r.uploaded).toHaveLength(2);
    expect(pastes).toEqual([]);
    expect(says()).toEqual(["Uploaded. The agent waits for your answer."]);
    expect(recentFor(T)).toHaveLength(2);
    const t = peekToasts()[0];
    expect(t.action?.label).toBe("Try again");
    ask(qc, false);
    t.action!.onClick();
    await until(() => expect(texts()).toEqual(["/up/p.png ", "@/up/n.txt "]));
    await until(() => expect(says().at(-1)).toBe("2 files are on the prompt. Type your message, then send."));
  });

  it("a question that comes up between two pastes holds back the second", async () => {
    const qc = liveRows(false);
    const real = globalThis.fetch;
    vi.stubGlobal("fetch", async (u: string, init: RequestInit) => {
      const res = await real(u, init);
      ask(qc, true);
      return res;
    });
    const r = await attachFiles(T, [png(), file("n.txt")], { harness, qc });
    expect(texts()).toEqual(["/up/p.png "]);
    expect(r.written.map((f) => f.name)).toEqual(["p.png"]);
    expect(says()).toEqual(["Uploaded. The agent waits for your answer."]);
  });

  it("a file from the Files tab is held the same; another terminal's question holds nothing", async () => {
    expect(await writeRefs(T, [answered("a.txt")], { harness, qc: liveRows(true) })).toEqual([]);
    expect(pastes).toEqual([]);
    expect(await writeRefs(T, [answered("a.txt")], { harness, qc: liveRows(true, "other") })).toHaveLength(1);
    expect(texts()).toEqual(["@/up/a.txt "]);
  });
});

describe.each(["claude", "omp"])("a status that is older than the answer (%s)", (harness) => {
  const blocked = (): QueryClient => {
    const qc = new QueryClient();
    qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "s1", harness, term: T, blocked: true }]);
    return qc;
  };

  it("the daemon looks, and says that nothing is asked: the file is written", async () => {
    screen = INPUT_BOX;
    asksNow = false;
    const r = await attachFiles(T, [png()], { harness, qc: blocked() });
    expect(r.written).toHaveLength(1);
    expect(texts()).toEqual(["/up/p.png "]);
    expect(says()).toEqual([]);
    expect(reads).toBe(1);
  });

  it("its word counts, whatever the screen looks like here", async () => {
    screen = INPUT_BOX;
    const r = await attachFiles(T, [png()], { harness, qc: blocked() });
    expect(r.written).toEqual([]);
    expect(says()).toEqual(["Uploaded. The agent waits for your answer."]);
  });

  it("a screen or rows that cannot be read hold the file back", async () => {
    asksNow = false;
    screen = {};
    expect((await attachFiles(T, [png()], { harness, qc: blocked() })).written).toEqual([]);
    screen = INPUT_BOX;
    asksNow = null;
    expect((await attachFiles(T, [png()], { harness, qc: blocked() })).written).toEqual([]);
    expect(pastes).toEqual([]);
  });

  it("no screen is read while nothing is asked", async () => {
    await attachFiles(T, [png()], { harness, qc: new QueryClient() });
    expect(texts()).toEqual(["/up/p.png "]);
    expect(reads).toBe(0);
  });
});

describe("a picture too large to be seen as one", () => {
  const big = (name = "big.png") => ({ ...answered(name, "image"), bytes: 20 * 1024 * 1024 + 1 });

  it("is said of omp alone, and only over 20 MiB", () => {
    expect(writtenSentence("omp", [big()])).toBe("big.png is too large for omp to see as a picture; its path is on the prompt. Type your message, then send.");
    expect(writtenSentence("omp", [big("a.png"), big("b.png"), answered("n.txt", "text", true)])).toBe(
      "n.txt is on the prompt. 2 files are too large for omp to see as pictures; their paths are on the prompt. Type your message, then send. A copy is kept in kb.",
    );
    expect(writtenSentence("omp", [{ ...big(), bytes: 20 * 1024 * 1024 }])).toBe("big.png is on the prompt. Type your message, then send.");
    expect(writtenSentence("omp", [{ ...big("big.pdf"), kind: "pdf" }])).toBe("big.pdf is on the prompt. Type your message, then send.");
    expect(writtenSentence("claude", [big()])).toBe("big.png is on the prompt. Type your message, then send.");
  });

  it("a mention behind it is kept apart from its bare path", async () => {
    setUploadTransport(async (r) => okAnswer(nameOf(r) === "big.png" ? big() : answered(nameOf(r))));
    await attachFiles(T, [file("big.png", "image/png"), file("n.txt")], { harness: "omp" });
    expect(texts()).toEqual(["/up/big.png ", " @/up/n.txt "]);
  });
});

describe("the words", () => {
  it("one file by its name, more by their number, a program that reads no files hears of the path", () => {
    expect(writtenSentence("claude", [answered("photo.png", "image")])).toBe("photo.png is on the prompt. Type your message, then send.");
    expect(writtenSentence("omp", [answered("a.txt"), answered("b.txt"), answered("c.txt")])).toBe("3 files are on the prompt. Type your message, then send.");
    expect(writtenSentence("bash", [answered("notes.txt")])).toBe("The path of notes.txt is on the prompt.");
    expect(writtenSentence("claude", [answered("notes.txt", "text", true)])).toBe("notes.txt is on the prompt. Type your message, then send. A copy is kept in kb.");
    expect(filesLabel([{ name: "a\u202eb.txt" }])).toBe("a\\u{202e}b.txt");
  });

  it("a picture from the clipboard is named by the time of the paste; a file with a name keeps it", () => {
    const now = new Date(2026, 0, 2, 9, 5, 7);
    const out = namePasted([png("image.png"), file("n.txt"), new File(["x"], "image.jpeg", { type: "image/jpeg" }), png("image2.png")], now);
    expect(out.map((f) => f.name)).toEqual(["screenshot-090507.png", "n.txt", "screenshot-090507-2.jpeg", "image2.png"]);
    expect(out[0].type).toBe("image/png");
  });
});
