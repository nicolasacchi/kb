// SEARCH - the requests of `POST /api/terms/search` and `POST /api/terms/search/past`: the text in the
// body and nowhere else, the terminal intent header, the reply passed through, a refusal as a typed error.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DriveError } from "../terminal/phone/driveApi";
import type { TermSearchPastReply } from "./generated/TermSearchPastReply";
import type { TermSearchReply } from "./generated/TermSearchReply";
import { searchPast, searchTerms } from "./termSearch";

const FOUND: TermSearchReply = {
  terms: [{ id: "abcd1234", hits: [{ text: "a needle", from_end: 3 }], more: false }],
  searched: 2,
  skipped: 0,
};

let calls: Array<{ url: string; init: RequestInit }> = [];
let reply: () => Response;
const json = (status: number, body: unknown): Response =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

beforeEach(() => {
  calls = [];
  reply = () => json(200, FOUND);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      calls.push({ url, init });
      return reply();
    }),
  );
});
afterEach(() => vi.unstubAllGlobals());

describe("searchTerms", () => {
  it("POSTs the text in the body, with the intent header and no token", async () => {
    const { signal } = new AbortController();
    await expect(searchTerms("needle & co", signal)).resolves.toEqual(FOUND);
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/terms/search");
    expect(calls[0].init.method).toBe("POST");
    expect(calls[0].init.signal).toBe(signal);
    expect(calls[0].init.headers).toEqual({
      Accept: "application/json",
      "Content-Type": "application/json",
      "X-Kb-Intent": "terminal",
    });
    expect(JSON.parse(String(calls[0].init.body))).toEqual({ text: "needle & co" });
  });

  it("a refusal is a DriveError with its problem type", async () => {
    reply = () => json(409, { type: "urn:kb:errors:terminal-runner-too-old", detail: "update kb-termd" });
    const err = (await searchTerms("needle", new AbortController().signal).catch((e: unknown) => e)) as DriveError;
    expect(err).toBeInstanceOf(DriveError);
    expect([err.status, err.type]).toEqual([409, "urn:kb:errors:terminal-runner-too-old"]);
  });
});

describe("searchPast", () => {
  const PAST: TermSearchPastReply = { schema: "kb-term-search-past/1", sessions: [], runs: [], more: false, partial: false };

  it("asks its own route with the same body and header", async () => {
    reply = () => json(200, PAST);
    const { signal } = new AbortController();
    await expect(searchPast("needle & co", signal)).resolves.toEqual(PAST);
    expect(calls.map((c) => c.url)).toEqual(["/api/terms/search/past"]);
    expect(calls[0].init.method).toBe("POST");
    expect(calls[0].init.signal).toBe(signal);
    expect(calls[0].init.headers).toMatchObject({ "X-Kb-Intent": "terminal" });
    expect(JSON.parse(String(calls[0].init.body))).toEqual({ text: "needle & co" });
  });

  it("a daemon without the route is a DriveError with its status", async () => {
    reply = () => new Response("", { status: 404 });
    const err = (await searchPast("needle", new AbortController().signal).catch((e: unknown) => e)) as DriveError;
    expect(err).toBeInstanceOf(DriveError);
    expect(err.status).toBe(404);
  });
});
