// RUNS - the client of the small terminals: the intent header on reads too, the paths, the body as it
// was given, and a refusal as the daemon's own sentence.

import { afterEach, describe, expect, it, vi } from "vitest";
import { DriveError } from "../terminal/phone/driveError";
import { findPrograms, goTermRun, readTermRun } from "./termRuns";

afterEach(() => vi.unstubAllGlobals());

const answering = (body: unknown, status = 200) => {
  const fn = vi.fn(async (_url: string, _init: RequestInit) => new Response(JSON.stringify(body), { status }));
  vi.stubGlobal("fetch", fn);
  return fn;
};

describe("termRuns", () => {
  it("reads carry the intent header and no body", async () => {
    const fn = answering({ text: "", cut: false });
    await readTermRun("t1", "r1");
    const [url, init] = fn.mock.calls[0];
    expect(url).toMatch(/\/api\/terms\/t1\/runs\/r1\/text$/);
    expect(new Headers(init.headers).get("X-Kb-Intent")).toBe("terminal");
    expect(init.body).toBeUndefined();
  });

  it("the words of an answer are never in an address", async () => {
    const fn = answering({ found: [true, false] });
    await findPrograms("t1", ["g++", "npm"]);
    const [url, init] = fn.mock.calls[0];
    expect(url).toMatch(/\/api\/terms\/t1\/runs\/programs$/);
    expect(init.method).toBe("POST");
    expect(JSON.parse(init.body as string)).toEqual({ names: ["g++", "npm"] });
  });

  it("what was confirmed is sent as it was shown", async () => {
    const fn = answering({});
    await goTermRun("t1", "r1", { from: 2, steps: ["echo  'a  b' "] });
    const [url, init] = fn.mock.calls[0];
    expect(url).toMatch(/\/runs\/r1\/go$/);
    expect(init.method).toBe("POST");
    expect(JSON.parse(init.body as string)).toEqual({ from: 2, steps: ["echo  'a  b' "] });
  });

  it("a refusal is the daemon's sentence", async () => {
    answering({ type: "urn:kb:errors:terminal-run-too-many", detail: "3 commands are running already." }, 409);
    const e = await readTermRun("t1", "r1").catch((x: unknown) => x);
    expect(e).toBeInstanceOf(DriveError);
    expect(e).toMatchObject({ status: 409, detail: "3 commands are running already." });
  });
});
