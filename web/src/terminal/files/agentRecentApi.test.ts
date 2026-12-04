// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DriveError } from "../phone/driveApi";
import { dirOf, freshness, listRecent } from "./agentRecentApi";

const ANSWER = {
  since_unix: 1_700_000_000,
  entries: [
    { path: "a/b/out.txt", name: "out.txt", bytes: 12, mtime_unix: 1_700_000_200 },
    { path: "notes.md", name: "notes.md", bytes: 3, mtime_unix: 1_700_000_100 },
  ],
  truncated: false,
  skipped: 1,
};

let fetchMock: ReturnType<typeof vi.fn>;
beforeEach(() => {
  fetchMock = vi.fn(async () => new Response(JSON.stringify(ANSWER), { status: 200 }));
  vi.stubGlobal("fetch", fetchMock);
});
afterEach(() => vi.unstubAllGlobals());

describe("listRecent", () => {
  it("asks ls?recent=1 with the intent header and returns the rows in server order", async () => {
    const a = await listRecent("t1");
    const [u, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(u).toBe("/api/terms/t1/ls?recent=1");
    expect((init.headers as Record<string, string>)["X-Kb-Intent"]).toBe("terminal");
    expect(a.entries.map((e) => e.path)).toEqual(["a/b/out.txt", "notes.md"]);
    expect(a.skipped).toBe(1);
  });

  it("drops rows without a string path or name and tolerates a missing list", async () => {
    fetchMock.mockResolvedValueOnce(
      new Response(JSON.stringify({ ...ANSWER, entries: [{ name: "x" }, null, { path: 3, name: "y" }, ANSWER.entries[1]] }), { status: 200 }),
    );
    expect((await listRecent("t1")).entries.map((e) => e.path)).toEqual(["notes.md"]);
    fetchMock.mockResolvedValueOnce(new Response("{}", { status: 200 }));
    expect((await listRecent("t1")).entries).toEqual([]);
  });

  it("throws a typed DriveError carrying the problem type", async () => {
    fetchMock.mockResolvedValueOnce(
      new Response(JSON.stringify({ type: "urn:kb:errors:terminal-runner-too-old", detail: "update kb-termd" }), { status: 501 }),
    );
    const e = await listRecent("t1").catch((x: unknown) => x);
    expect(e).toBeInstanceOf(DriveError);
    expect((e as DriveError).status).toBe(501);
    expect((e as DriveError).type).toBe("urn:kb:errors:terminal-runner-too-old");
  });
});

describe("helpers", () => {
  it("dirOf is the directory part", () => {
    expect(dirOf("out.txt")).toBe("");
    expect(dirOf("a/b/out.txt")).toBe("a/b");
  });
  it("freshness words", () => {
    expect(freshness(0)).toBe("Listed now");
    expect(freshness(59_000)).toBe("Listed now");
    expect(freshness(120_000)).toBe("Listed 2m ago");
    expect(freshness(3 * 3600_000)).toBe("Listed 3h ago");
    expect(freshness(-5)).toBe("Listed now");
  });
});
