import { describe, expect, it } from "vitest";
import { idLinkAtCell, idLinksAtRow, idTargetFor, type IdLinkCtx } from "./idLinks";
import type { RowSource } from "./links";

const SID = "11111111-2222-4333-8444-555555555555";
const UUID = "3f2a9c1e-5b7d-4e21-9a40-1c2d3e4f5a6b";
const ON: IdLinkCtx = { dispatchEnabled: true, boundSid: SID };

function src(rows: Array<[string, boolean]>): RowSource {
  return { length: rows.length, row: (y) => (rows[y] ? { text: rows[y][0], wrapped: rows[y][1] } : null) };
}
const one = (t: string, ctx: IdLinkCtx = ON) => idLinksAtRow(src([[t, false]]), 0, 80, ctx).map((r) => r.target.text);

describe("idTargetFor", () => {
  it("a d-N token targets the board filtered by the bound session and addressed to that act", () => {
    const t = idTargetFor("d-12", ON)!;
    expect(t.kind).toBe("dispatch");
    expect(t.go).toMatch(/^\/dispatch/);
    expect(t.go).toContain(SID);
    expect(t.go).toBe(`/dispatch?session=${SID}&act=d-12`);
  });

  it("a UUID targets its session page, in any case, with no gates", () => {
    const off: IdLinkCtx = { dispatchEnabled: false, boundSid: undefined };
    expect(idTargetFor(UUID, off)?.go).toBe(`/sessions/${UUID}`);
    expect(idTargetFor(UUID.toUpperCase(), off)?.kind).toBe("session");
  });

  it("gates: dispatch off or no verified session means no d-N link; the terminal's own UUID is never linked", () => {
    expect(idTargetFor("d-12", { dispatchEnabled: false, boundSid: SID })).toBeNull();
    expect(idTargetFor("d-12", { dispatchEnabled: true, boundSid: undefined })).toBeNull();
    expect(idTargetFor("d-12", { dispatchEnabled: true, boundSid: "" })).toBeNull();
    expect(idTargetFor(SID, ON)).toBeNull();
  });
});

describe("idLinksAtRow", () => {
  it("finds both kinds on one row with 1-based cells", () => {
    const r = idLinksAtRow(src([[`act d-12 for ${UUID}`, false]]), 0, 80, ON);
    expect(r.map((x) => x.target.kind)).toEqual(["dispatch", "session"]);
    expect(r[0].start).toEqual({ x: 5, y: 1 });
    expect(r[0].end).toEqual({ x: 8, y: 1 });
    expect(r[1].start).toEqual({ x: 14, y: 1 });
  });

  it("lookalikes never link", () => {
    for (const t of [
      "d-12a", "d-", "ad-5", "d-5-x", "x-d-5", "abc1234", "3f2a9c1e", "3f2a9c1e-5b7d-4e21-9a40",
      "3f2a9c1e-5b7d-4e21-9a40-1c2d3e4f5a6", "3f2a9c1e-5b7d-4e21-9a40-1c2d3e4f5a6b7",
      "3f2a9c1e-5b7d-4e21-9a40-1c2d3e4f5a6b-extra", "3f2a9c1e-5b7d-4e21-9a4-01c2d3e4f5a6b",
    ]) {
      expect(one(`see ${t} here`), t).toEqual([]);
    }
  });

  it("a token at column 1 and at the last column links", () => {
    expect(one("d-7 x")).toEqual(["d-7"]);
    const r = idLinksAtRow(src([["x".repeat(6) + " d-77", false]]), 0, 11, ON);
    expect(r).toHaveLength(1);
    expect(r[0].end).toEqual({ x: 11, y: 1 });
  });

  it("a token split across two or three wrapped rows matches, from any of the rows", () => {
    const u = UUID;
    const r2: Array<[string, boolean]> = [["go " + u.slice(0, 11), false], [u.slice(11, 25), true], [u.slice(25) + " end", true]];
    for (const y of [0, 1, 2]) {
      const got = idLinksAtRow(src(r2), y, 14, ON);
      expect(got.map((g) => g.target.text), `row ${y}`).toEqual([u]);
      expect(got[0].start).toEqual({ x: 4, y: 1 });
      expect(got[0].end.y).toBe(3);
    }
    expect(idLinkAtCell(src(r2), 14, 5, 1, ON)?.target.text).toBe(u);
    expect(idLinkAtCell(src(r2), 14, 1, 0, ON)).toBeNull();
  });

  it("hard-wrapped rows never join", () => {
    const rows: Array<[string, boolean]> = [["go " + UUID.slice(0, 11), false], [UUID.slice(11), false]];
    expect(idLinksAtRow(src(rows), 0, 14, ON)).toEqual([]);
    expect(idLinksAtRow(src(rows), 1, 14, ON)).toEqual([]);
  });

  it("a URL wins over a token inside it", () => {
    expect(one(`see https://a.dev/s/${UUID} now`)).toEqual([]);
    expect(one("see https://a.dev/d-1 now d-2")).toEqual(["d-2"]);
  });

  it("so does an address that the program broke: an id on its second row is no link of its own", () => {
    const head = `https://a.dev/${"x".repeat(25)}`;
    const rows: Array<[string, boolean]> = [[` ${head}`, false], [` /s/${UUID} d-2`, false]];
    expect(idLinksAtRow(src(rows), 1, 41, ON).map((r) => r.target.text)).toEqual(["d-2"]);
    // With room left behind the address the rows are two things.
    expect(idLinksAtRow(src(rows), 1, 60, ON).map((r) => r.target.text)).toEqual([UUID, "d-2"]);
  });

  it("gates carry through to the row scan", () => {
    expect(one("d-3", { dispatchEnabled: false, boundSid: SID })).toEqual([]);
    expect(one(`d-3 ${UUID}`, { dispatchEnabled: true, boundSid: undefined })).toEqual([UUID]);
  });

  it("defines no token grammar of its own", async () => {
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(p: string, enc: "utf8"): string };
    const text = fs.readFileSync(decodeURIComponent(new URL("./idLinks.ts", import.meta.url).pathname), "utf8");
    expect(text).not.toMatch(/d-\\?d|\[0-9a-f\]|\{8\}/i);
    expect(text).toContain("DISPATCH_TOKEN");
  });
});
