// T18 — the Drive REST client: every POST carries the intent header and the
// viewer, the Claude guard runs before any request, and an upload is refused
// client-side before it is fetched.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { composeHere } from "../composeHere";
import { lineFact } from "./lineFact";
import {
  DriveError,
  PROMPT_CHANGED_TYPE,
  paste,
  pressEnter,
  releaseSize,
  sendChord,
  sendKey,
  sendKeys,
  sendText,
  takeSize,
  type Drive,
} from "./driveApi";

const mem = new Map<string, string>();
Object.defineProperty(globalThis, "localStorage", {
  configurable: true,
  value: {
    getItem: (k: string) => mem.get(k) ?? null,
    setItem: (k: string, v: string) => void mem.set(k, v),
    removeItem: (k: string) => void mem.delete(k),
    clear: () => mem.clear(),
    key: (i: number) => [...mem.keys()][i] ?? null,
    get length() {
      return mem.size;
    },
  },
});

interface Call {
  url: string;
  init: RequestInit;
}

let calls: Call[] = [];
let replies: Array<Response | (() => Response)> = [];

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
}

beforeEach(() => {
  localStorage.clear();
  lineFact.clear("abcd1234");
  calls = [];
  replies = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      calls.push({ url, init });
      const next = replies.shift();
      if (next === undefined) return json(200, {});
      return typeof next === "function" ? next() : next;
    }),
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
});

const mkDrive = (over: Partial<Drive> = {}): Drive => ({
  termId: "abcd1234",
  harness: "omp",
  viewer: "ws-abc1234567",
  confirm: vi.fn(async () => true),
  ...over,
});

const headers = (c: Call): Record<string, string> => c.init.headers as Record<string, string>;
const body = (c: Call): Record<string, unknown> => JSON.parse(String(c.init.body)) as Record<string, unknown>;

describe("every JSON POST", () => {
  it("carries the terminal intent header, JSON content type and the viewer", async () => {
    const d = mkDrive();
    await paste(d, "hi");
    await pressEnter(d);
    await sendKey(d, "Tab");
    await takeSize(d, 50, 20);
    expect(calls.map((c) => c.url)).toEqual([
      "/api/terms/abcd1234/paste",
      "/api/terms/abcd1234/enter",
      "/api/terms/abcd1234/keys",
      "/api/terms/abcd1234/take-size",
    ]);
    for (const c of calls) {
      expect(c.init.method).toBe("POST");
      expect(headers(c)["X-Kb-Intent"]).toBe("terminal");
      expect(headers(c)["Content-Type"]).toBe("application/json");
      expect(body(c).viewer).toBe("ws-abc1234567");
      // Same-origin only: no token, and never a hand-set Origin.
      expect(headers(c).Authorization).toBeUndefined();
      expect(headers(c).Origin).toBeUndefined();
    }
    expect(body(calls[0])).toEqual({ text: "hi", viewer: "ws-abc1234567" });
    expect(body(calls[2])).toEqual({ keys: ["Tab"], viewer: "ws-abc1234567" });
    expect(body(calls[3])).toEqual({ cols: 50, rows: 20, viewer: "ws-abc1234567" });
  });

  it("release-size posts exactly `{}` (the route rejects unknown fields, so no viewer) with the intent header", async () => {
    await releaseSize(mkDrive());
    expect(calls.map((c) => c.url)).toEqual(["/api/terms/abcd1234/release-size"]);
    expect(calls[0].init.method).toBe("POST");
    expect(body(calls[0])).toEqual({});
    expect(headers(calls[0])["X-Kb-Intent"]).toBe("terminal");
  });

  it("omits the viewer when the tap named none (an older tap)", async () => {
    await paste(mkDrive({ viewer: null }), "hi");
    expect(body(calls[0])).toEqual({ text: "hi" });
  });

  it("turns a problem+json answer into a DriveError carrying the detail verbatim", async () => {
    replies.push(
      json(409, { type: "urn:kb:errors:terminal-conflict", title: "Conflict", detail: "grid is owned by desk-1" }),
    );
    const err = await takeSize(mkDrive(), 50, 20).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(DriveError);
    expect((err as DriveError).status).toBe(409);
    expect((err as DriveError).type).toBe("urn:kb:errors:terminal-conflict");
    expect((err as DriveError).detail).toBe("grid is owned by desk-1");
  });

  it("falls back to the status line for a bodiless answer (terminal disabled)", async () => {
    replies.push(new Response(null, { status: 404, statusText: "Not Found" }));
    const err = (await paste(mkDrive(), "x").catch((e: unknown) => e)) as DriveError;
    expect(err.status).toBe(404);
    expect(err.detail).toBe("404 Not Found");
  });
});

describe("sendKey and sendText: the one guard", () => {
  it("asks before ANY request for claude Left, and declining sends nothing", async () => {
    const confirm = vi.fn(async () => false);
    const d = mkDrive({ harness: "claude", confirm });
    const r = await sendKey(d, "Left");
    expect(r).toEqual({ kind: "declined" });
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(calls).toHaveLength(0);
  });

  it("sends the key once the operator confirms", async () => {
    const confirm = vi.fn(async () => true);
    const r = await sendKey(mkDrive({ harness: "claude", confirm }), "Left");
    expect(r).toEqual({ kind: "sent" });
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(calls).toHaveLength(1);
  });

  it("never asks for another key or another harness", async () => {
    const confirm = vi.fn(async () => true);
    await sendKey(mkDrive({ harness: "claude", confirm }), "Right");
    await sendKey(mkDrive({ harness: "omp", confirm }), "Left");
    expect(confirm).not.toHaveBeenCalled();
    expect(calls).toHaveLength(2);
  });

  it("asks before pasting exactly `/bg` on claude; declining writes nothing", async () => {
    const confirm = vi.fn(async () => false);
    const r = await sendText(mkDrive({ harness: "claude", confirm }), "/bg", { enter: false });
    expect(r).toEqual({ kind: "declined" });
    expect(calls).toHaveLength(0);
  });

  it("without enter, only pastes", async () => {
    await sendText(mkDrive(), "/compact", { enter: false });
    expect(calls.map((c) => c.url)).toEqual(["/api/terms/abcd1234/paste"]);
  });

  it("a failed paste throws (nothing was written)", async () => {
    replies.push(json(422, { type: "urn:kb:errors:terminal-refused", detail: "multi-line paste refused" }));
    await expect(sendText(mkDrive(), "a\nb", { enter: true })).rejects.toBeInstanceOf(DriveError);
    expect(calls).toHaveLength(1);
  });
});

describe("while the terminal is shown as its conversation alone", () => {
  it("text without Enter goes into the message being written; what is meant for the prompt, or sent, goes there", async () => {
    const insert = vi.fn();
    const end = composeHere("abcd1234", { insert, send: vi.fn(), openTerminal: vi.fn(), refuses: () => null, attached: vi.fn() });
    try {
      expect(await sendText(mkDrive(), "a saved prompt", { enter: false })).toEqual({ kind: "sent" });
      await paste(mkDrive(), "/a/path");
      expect(insert.mock.calls).toEqual([["a saved prompt"], ["/a/path"]]);
      expect(calls).toHaveLength(0);
      // Another terminal's prompt is its own.
      await sendText(mkDrive({ termId: "other" }), "x", { enter: false });
      await sendText(mkDrive(), "/model", { enter: false, toPrompt: true });
      await sendText(mkDrive(), "go on", { enter: true });
      expect(calls.map((c) => c.url)).toEqual(["/api/terms/other/paste", "/api/terms/abcd1234/paste", "/api/terms/abcd1234/paste"]);
    } finally {
      end();
    }
    await sendText(mkDrive(), "a saved prompt", { enter: false });
    expect(calls).toHaveLength(4);
    expect(insert).toHaveBeenCalledTimes(2);
  });
});

describe("sendText with enter is ONE round trip (FUPHONESEND)", () => {
  it("posts a single paste carrying enter:true and no separate enter request", async () => {
    replies.push(json(200, { paste_only: false, bracketed: true, entered: true }));
    const r = await sendText(mkDrive(), "hello", { enter: true });
    expect(r).toEqual({ kind: "sent" });
    expect(calls.map((c) => c.url)).toEqual(["/api/terms/abcd1234/paste"]);
    expect(body(calls[0])).toEqual({ text: "hello", enter: true, viewer: "ws-abc1234567" });
  });

  it("for a terminal nobody looks at it asks the daemon to write only while that is free; a refusal feeds no line fact", async () => {
    await sendText(mkDrive({ viewer: null }), "/compact", { enter: true, ifFree: true });
    expect(body(calls[0])).toEqual({ text: "/compact", enter: true, if_free: true });
    replies.push(json(409, { type: "urn:kb:errors:term-blocked", detail: "blocked" }));
    await expect(sendText(mkDrive(), "hello", { enter: true, ifFree: true })).rejects.toBeInstanceOf(DriveError);
    expect(lineFact.get("abcd1234")).toBe(false);
  });

  it("without enter the body carries no enter key", async () => {
    await sendText(mkDrive(), "/compact", { enter: false });
    expect(body(calls[0])).toEqual({ text: "/compact", viewer: "ws-abc1234567" });
  });

  it("entered:false in a 200 is pasted-not-sent, conflict when the refusal was 409", async () => {
    replies.push(
      json(200, {
        paste_only: false,
        bracketed: true,
        entered: false,
        enter_error: { status: 409, type: "urn:kb:errors:term-blocked", detail: "the bound session is blocked" },
      }),
    );
    const r = await sendText(mkDrive(), "hello", { enter: true });
    expect(r).toEqual({ kind: "pasted-not-sent", detail: "the bound session is blocked", conflict: true });
    replies.push(
      json(200, { paste_only: false, bracketed: true, entered: false, enter_error: { status: 503, type: "x", detail: "runner down" } }),
    );
    const r2 = await sendText(mkDrive(), "hello", { enter: true });
    expect(r2).toEqual({ kind: "pasted-not-sent", detail: "runner down", conflict: false });
  });

  it("a failed combined request throws (nothing was written)", async () => {
    replies.push(json(422, { type: "urn:kb:errors:terminal-refused", detail: "multi-line paste refused" }));
    await expect(sendText(mkDrive(), "a\nb", { enter: true })).rejects.toBeInstanceOf(DriveError);
    expect(calls).toHaveLength(1);
  });
});

describe("sendKeys: several keys in one request", () => {
  it("posts one request carrying every key in order, with the viewer and intent header", async () => {
    const r = await sendKeys(mkDrive(), ["Down", "Enter"]);
    expect(r).toEqual({ kind: "sent" });
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/terms/abcd1234/keys");
    expect(body(calls[0])).toEqual({ keys: ["Down", "Enter"], viewer: "ws-abc1234567" });
    expect(headers(calls[0])["X-Kb-Intent"]).toBe("terminal");
  });

  it("an answer names its prompt in the same request", async () => {
    await sendKeys(mkDrive({ viewer: null }), ["1"], "ab12");
    expect(body(calls[0])).toEqual({ keys: ["1"], prompt: "ab12" });
  });

  it("applies the claude guard to each key; declining sends nothing", async () => {
    const confirm = vi.fn(async () => false);
    const r = await sendKeys(mkDrive({ harness: "claude", confirm }), ["Enter", "Left"]);
    expect(r).toEqual({ kind: "declined" });
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(calls).toHaveLength(0);
  });
});

describe("what leaves together arrives in order", () => {
  it("an Enter behind a paste waits for its answer, and is not sent when the Enter of a Send was refused", async () => {
    replies.push(json(200, { entered: true }));
    const d = mkDrive();
    await Promise.all([sendText(d, "one", { enter: true }), pressEnter(d), sendKey(d, "Down")]);
    expect(calls.map((c) => c.url.split("/").pop())).toEqual(["paste", "enter", "keys"]);

    calls = [];
    replies.push(json(200, { entered: false, enter_error: { status: 409, detail: "busy" } }));
    const [first, second] = await Promise.allSettled([sendText(d, "two", { enter: true }), sendKey(d, "Down")]);
    expect(first).toEqual({ status: "fulfilled", value: { kind: "pasted-not-sent", detail: "busy", conflict: true } });
    expect(second.status).toBe("rejected");
    expect(calls).toHaveLength(1);
  });

  it("an answer to a question goes behind the input before it; when it is refused, the key after it does not go", async () => {
    replies.push(json(200, {}), json(409, { type: PROMPT_CHANGED_TYPE, detail: "changed" }));
    const d = mkDrive();
    const all = await Promise.allSettled([paste(d, "x"), sendKeys(d, ["Enter"], "ab12"), sendKey(d, "Down")]);
    // The key behind it was meant for the same question.
    expect(all.map((r) => r.status)).toEqual(["fulfilled", "rejected", "rejected"]);
    expect(calls.map((c) => c.url.split("/").pop())).toEqual(["paste", "keys"]);
    expect(body(calls[1]).prompt).toBe("ab12");
  });

  it("a chord sends its keys in order, with no key made later between them", async () => {
    const d = mkDrive();
    await Promise.all([sendChord(d, ["Esc", "Esc", "Up"]), sendKey(d, "Tab")]);
    expect(calls.map((c) => body(c).keys)).toEqual([["Esc"], ["Esc"], ["Up", "Tab"]]);
  });

  it("a Ctrl-C goes before an answer that still waits for its turn, and the answer is not sent after it", async () => {
    const d = mkDrive();
    const before = paste(d, "x");
    const answer = sendKeys(d, ["Enter"], "ab12").catch((e: unknown) => e);
    await sendKey(d, "C-c");
    expect(await answer).toBeInstanceOf(DriveError);
    await before;
    await sendKey(d, "Tab");
    expect(calls.slice(1).map((c) => body(c).keys)).toEqual([["C-c"], ["Tab"]]);
  });

  it("a chord that is a Ctrl-C does not wait for the request before it", async () => {
    const d = mkDrive();
    const first = paste(d, "x");
    const stop = sendChord(d, ["C-c"]);
    expect(calls).toHaveLength(2);
    await Promise.all([first, stop]);
  });

  it("Left asks while an Enter is on its way: the line will be empty", async () => {
    const confirm = vi.fn(async () => false);
    const d = mkDrive({ harness: "claude", confirm });
    lineFact.set(d.termId, true);
    const enter = pressEnter(d);
    expect(await sendKey(d, "Left")).toEqual({ kind: "declined" });
    await enter;
    expect(confirm).toHaveBeenCalledTimes(1);
  });
});

describe("TERMLEFT: Left asks only when the line may be empty", () => {
  it("a text sent without Enter lets Left through; a submit makes it ask again", async () => {
    const confirm = vi.fn(async () => true);
    const d = mkDrive({ harness: "claude", confirm });
    await sendText(d, "abc", { enter: false });
    await sendKey(d, "Left");
    expect(confirm).not.toHaveBeenCalled();
    await sendText(d, "abc", { enter: true });
    await sendKey(d, "Left");
    expect(confirm).toHaveBeenCalledTimes(1);
  });

  it("a fresh terminal asks once, and Ctrl-C / Esc / Enter clear the fact", async () => {
    const confirm = vi.fn(async () => true);
    const d = mkDrive({ harness: "claude", confirm });
    await sendKey(d, "Left");
    expect(confirm).toHaveBeenCalledTimes(1);
    confirm.mockClear();
    for (const key of ["C-c", "Esc", "Enter", "C-u"] as const) {
      await paste(d, "x");
      await sendKey(d, "Left");
      expect(confirm, `Left after text, before ${key}`).not.toHaveBeenCalled();
      await sendKey(d, key);
      await sendKey(d, "Left");
      expect(confirm, `Left after ${key}`).toHaveBeenCalledTimes(1);
      confirm.mockClear();
    }
  });

  it("sendKeys skips the ask on a non-empty line", async () => {
    const confirm = vi.fn(async () => true);
    const d = mkDrive({ harness: "claude", confirm });
    await paste(d, "x");
    await sendKeys(d, ["Left"]);
    expect(confirm).not.toHaveBeenCalled();
  });

  it("the suppression flag skips the ask, and a typed /bg still asks", async () => {
    const confirm = vi.fn(async () => true);
    const d = mkDrive({ harness: "claude", confirm });
    localStorage.setItem("kb.term.leftok.abcd1234", "1");
    await sendKey(d, "Left");
    expect(confirm).not.toHaveBeenCalled();
    await sendText(d, "/bg", { enter: true });
    expect(confirm).toHaveBeenCalledTimes(1);
  });
});
