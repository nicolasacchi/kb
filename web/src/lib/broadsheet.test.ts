import { describe, expect, it } from "vitest";
import type { DocSummary } from "../api/client";
import {
  isoWeekInfo,
  mastheadVolume,
  recencyDecay,
  scoreDoc,
} from "./broadsheet";

function doc(partial: Partial<DocSummary> & { id: string }): DocSummary {
  return {
    title: partial.id,
    path: `${partial.id}.html`,
    folder: "",
    source_relative: `${partial.id}.html`,
    ...partial,
  };
}

const DAY = 86_400;

describe("recencyDecay", () => {
  it("returns 0 for a missing mtime", () => {
    expect(recencyDecay(null, Date.now())).toBe(0);
    expect(recencyDecay(undefined, Date.now())).toBe(0);
  });

  it("is 1 at age zero and 0.5 at exactly one half-life", () => {
    const nowMs = 1_700_000_000_000;
    const mtimeUnix = nowMs / 1000;
    expect(recencyDecay(mtimeUnix, nowMs)).toBeCloseTo(1);
    const halfLifeAgo = mtimeUnix - 30 * DAY;
    expect(recencyDecay(halfLifeAgo, nowMs)).toBeCloseTo(0.5, 6);
  });

  it("clamps a future mtime (clock skew) to age zero, never above 1", () => {
    const nowMs = 1_700_000_000_000;
    const future = nowMs / 1000 + DAY;
    expect(recencyDecay(future, nowMs)).toBeCloseTo(1);
  });
});

describe("scoreDoc", () => {
  it("decomposes into word x recency x comment factors", () => {
    const nowMs = 1_700_000_000_000;
    const d = doc({ id: "a", word_count: 999, mtime_unix: nowMs / 1000 });
    const e = scoreDoc(d, 2, nowMs);
    expect(e.wordFactor).toBeCloseTo(Math.log(1000));
    expect(e.recencyFactor).toBeCloseTo(1);
    expect(e.commentFactor).toBeCloseTo(1.5); // 1 + 2/4
    expect(e.score).toBeCloseTo(e.wordFactor * e.recencyFactor * e.commentFactor);
  });

  it("treats missing word_count as zero (score zero, not excluded)", () => {
    const nowMs = 1_700_000_000_000;
    const d = doc({ id: "a", mtime_unix: nowMs / 1000 });
    const e = scoreDoc(d, 0, nowMs);
    expect(e.wordFactor).toBe(0);
    expect(e.score).toBe(0);
  });

  it("caps the comment bonus at 4 open comments", () => {
    const nowMs = 1_700_000_000_000;
    const d = doc({ id: "a", word_count: 100, mtime_unix: nowMs / 1000 });
    expect(scoreDoc(d, 4, nowMs).commentFactor).toBeCloseTo(2);
    expect(scoreDoc(d, 40, nowMs).commentFactor).toBeCloseTo(2);
  });
});

describe("isoWeekInfo", () => {
  // Cross-checked against the standard ISO-8601 week algorithm
  // (Thursday-anchored) for every classic year-boundary case.
  const cases: [string, { isoYear: number; week: number }][] = [
    ["2015-12-28T00:00:00", { isoYear: 2015, week: 53 }],
    ["2015-12-31T00:00:00", { isoYear: 2015, week: 53 }],
    ["2016-01-01T00:00:00", { isoYear: 2015, week: 53 }],
    ["2016-01-04T00:00:00", { isoYear: 2016, week: 1 }],
    ["2020-12-28T00:00:00", { isoYear: 2020, week: 53 }],
    ["2020-12-31T00:00:00", { isoYear: 2020, week: 53 }],
    ["2021-01-01T00:00:00", { isoYear: 2020, week: 53 }],
    ["2021-01-04T00:00:00", { isoYear: 2021, week: 1 }],
    ["2018-01-01T00:00:00", { isoYear: 2018, week: 1 }],
    ["2018-12-31T00:00:00", { isoYear: 2019, week: 1 }],
    ["2026-01-01T00:00:00", { isoYear: 2026, week: 1 }],
    ["2026-12-28T00:00:00", { isoYear: 2026, week: 53 }],
    ["2026-12-31T00:00:00", { isoYear: 2026, week: 53 }],
    ["2027-01-01T00:00:00", { isoYear: 2026, week: 53 }],
    ["2025-12-29T00:00:00", { isoYear: 2026, week: 1 }],
  ];
  for (const [iso, expected] of cases) {
    it(`${iso} -> isoYear ${expected.isoYear}, week ${expected.week}`, () => {
      expect(isoWeekInfo(new Date(iso))).toEqual(expected);
    });
  }
});

describe("mastheadVolume", () => {
  it("zero-pads the week to 2 digits", () => {
    expect(mastheadVolume(new Date("2026-01-01T00:00:00").getTime())).toBe(
      "Vol. 2026 · No. 01",
    );
  });

  it("renders a double-digit week without extra padding", () => {
    expect(mastheadVolume(new Date("2026-12-31T00:00:00").getTime())).toBe(
      "Vol. 2026 · No. 53",
    );
  });
});
