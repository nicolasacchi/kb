// EXEC - the request of `POST /api/terms/{id}/exec`: the URL, the terminal intent header, the
// contract body, the reply passed through, and a non-2xx answer as a typed error with its problem
// type. Everything here is invented.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DriveError } from "../terminal/phone/driveApi";
import { setDaemonBase } from "./base";
import type { TermExecReply } from "./generated/TermExecReply";
import { TERM_EXEC_DISABLED_TYPE, termExec } from "./termExec";

interface Call {
  url: string;
  init: RequestInit;
}

let calls: Call[] = [];
let reply: () => Response = () => json(200, {});

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
}

const headers = (c: Call): Record<string, string> => c.init.headers as Record<string, string>;
const body = (c: Call): Record<string, unknown> => JSON.parse(String(c.init.body)) as Record<string, unknown>;

const DONE: TermExecReply = { state: "exited", exit_code: 0, signal: null, output: "ok\n", truncated: false, duration_ms: 12 };

beforeEach(() => {
  calls = [];
  reply = () => json(200, DONE);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      calls.push({ url, init });
      return reply();
    }),
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
  setDaemonBase("");
});

describe("termExec", () => {
  it("POSTs the command and the shell to the terminal's exec route with the intent header", async () => {
    await expect(termExec("abcd1234", { command: "npm test", shell: "bash" })).resolves.toEqual(DONE);
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/terms/abcd1234/exec");
    expect(calls[0].init.method).toBe("POST");
    expect(headers(calls[0])).toEqual({
      Accept: "application/json",
      "Content-Type": "application/json",
      "X-Kb-Intent": "terminal",
    });
    // Same origin only: no token, and never a hand-set Origin.
    expect(headers(calls[0]).Authorization).toBeUndefined();
    expect(headers(calls[0]).Origin).toBeUndefined();
    // Exactly the contract's fields: no viewer, and no timeout unless one was asked for.
    expect(body(calls[0])).toEqual({ command: "npm test", shell: "bash" });
  });

  it("sends a timeout only when asked, under the wire name", async () => {
    await termExec("abcd1234", { command: "make check", shell: "zsh", timeoutSecs: 5 });
    expect(body(calls[0])).toEqual({ command: "make check", shell: "zsh", timeout_secs: 5 });
  });

  it("escapes the terminal id and follows the daemon base", async () => {
    setDaemonBase("https://kb.example.test/");
    await termExec("a/b c", { command: "ls", shell: "sh" });
    expect(calls[0].url).toBe("https://kb.example.test/api/terms/a%2Fb%20c/exec");
  });

  it("a refused run is a reply, not a throw", async () => {
    const busy: TermExecReply = { state: "busy", exit_code: null, signal: null, output: "", truncated: false, duration_ms: 0 };
    reply = () => json(200, busy);
    await expect(termExec("abcd1234", { command: "ls", shell: "sh" })).resolves.toEqual(busy);
  });

  it("a 404 of a daemon with the feature off is a DriveError carrying the problem type", async () => {
    reply = () => json(404, { type: TERM_EXEC_DISABLED_TYPE, title: "Not Found", detail: "terminal exec is disabled" });
    const err = await termExec("abcd1234", { command: "ls", shell: "sh" }).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(DriveError);
    expect((err as DriveError).status).toBe(404);
    expect((err as DriveError).type).toBe("urn:kb:errors:terminal-exec-disabled");
    expect((err as DriveError).detail).toBe("terminal exec is disabled");
    expect(calls).toHaveLength(1);
  });

  it("a 400 for a refused command carries its type and detail; a bodiless refusal carries the status line", async () => {
    reply = () => json(400, { type: "urn:kb:errors:bad-request", title: "Bad Request", detail: "command must be one line" });
    const bad = (await termExec("abcd1234", { command: "ls", shell: "sh" }).catch((e: unknown) => e)) as DriveError;
    expect(bad).toBeInstanceOf(DriveError);
    expect(bad.status).toBe(400);
    expect(bad.type).toBe("urn:kb:errors:bad-request");
    expect(bad.detail).toBe("command must be one line");
    reply = () => new Response(null, { status: 403, statusText: "Forbidden" });
    const gate = (await termExec("abcd1234", { command: "ls", shell: "sh" }).catch((e: unknown) => e)) as DriveError;
    expect(gate).toBeInstanceOf(DriveError);
    expect(gate.status).toBe(403);
    expect(gate.type).toBeNull();
    expect(gate.detail).toBe("403 Forbidden");
  });
});
