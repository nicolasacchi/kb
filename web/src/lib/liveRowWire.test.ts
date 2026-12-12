import { describe, expect, it } from "vitest";
import { rowName, rowRequest } from "./liveRowWire";
import { DEFAULT_NOW_VIEW, getNowView, NOW_VIEW_KEY, setNowView } from "./nowViewPref";
import type { LiveStatusRow } from "../api/sessions";

const base = {
  session_id: "s1",
  harness: "claude",
  holder: "agent",
  state: "working",
  source: "hook",
  confidence: "observed",
  since_unix: 1,
  since_secs: 0,
  resume: "r",
  blocked: false,
} as LiveStatusRow;

describe("rowRequest", () => {
  it("is undefined when the field is absent or not an object (today's daemon)", () => {
    expect(rowRequest(base)).toBeUndefined();
    expect(rowRequest({ ...base, request: "nope" } as unknown as LiveStatusRow)).toBeUndefined();
  });
  it("drops an unknown kind and keeps only valid, capped fields", () => {
    expect(rowRequest({ ...base, request: { kind: "weird" } } as unknown as LiveStatusRow)).toBeUndefined();
    const r = rowRequest({
      ...base,
      request: { kind: "question", question: " Q? ", options: ["a", "", "b", "c", "d", "e", 7] },
    } as unknown as LiveStatusRow);
    expect(r).toEqual({ kind: "question", question: "Q?", options: ["a", "b", "c", "d"] });
  });
});

describe("rowName", () => {
  it("uses the project/title/cwd/id ladder when the daemon sent no name", () => {
    expect(rowName({ ...base, project: "alpha" })).toEqual({ text: "alpha", fallback: false });
    expect(rowName(base)).toEqual({ text: "s1", fallback: false });
  });
  it("uses the daemon name and flags a fallback source", () => {
    expect(rowName({ ...base, name: "n", name_source: "native" } as unknown as LiveStatusRow)).toEqual({ text: "n", fallback: false });
    expect(rowName({ ...base, name: "p · 1234", name_source: "fallback" } as unknown as LiveStatusRow)).toEqual({
      text: "p · 1234",
      fallback: true,
    });
  });
});

describe("nowViewPref", () => {
  const mem = () => {
    const m = new Map<string, string>();
    return {
      m,
      getItem: (k: string) => m.get(k) ?? null,
      setItem: (k: string, v: string) => void m.set(k, v),
      removeItem: (k: string) => void m.delete(k),
    };
  };
  it("defaults to folder, stores only the non-default choice", () => {
    const s = mem();
    expect(getNowView(s)).toBe(DEFAULT_NOW_VIEW);
    setNowView("state", s);
    expect(s.m.get(NOW_VIEW_KEY)).toBe("state");
    expect(getNowView(s)).toBe("state");
    setNowView("folder", s);
    expect(s.m.has(NOW_VIEW_KEY)).toBe(false);
  });
  it("degrades to the default when storage is missing or throws", () => {
    expect(getNowView(null)).toBe("folder");
    const bad = { getItem: () => { throw new Error("x"); }, setItem: () => { throw new Error("x"); }, removeItem: () => {} };
    expect(getNowView(bad)).toBe("folder");
    expect(() => setNowView("state", bad)).not.toThrow();
  });
});
