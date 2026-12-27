import { describe, expect, it } from "vitest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { toldSince, toldStep, type ToldReading } from "./toldModel";

const row = (told: unknown) => ({ told }) as Pick<LiveStatusRow, "told">;

describe("toldSince", () => {
  it("is the line until the terminal was looked at, also when nobody ever looked", () => {
    const live = row({ text: " It is\nlive ", at_unix: 500 });
    const line = { text: "It is live", at: 500 };
    expect(toldSince(live, null)).toEqual(line);
    expect(toldSince(live, 499_999)).toEqual(line);
    expect(toldSince(live, 500_000)).toBeNull();
  });

  it("is nothing for a row without one, and for what is no line", () => {
    expect(toldSince(null, null)).toBeNull();
    for (const told of [undefined, null, "x", {}, { text: 1, at_unix: 5 }, { text: "x" }, { text: "x", at_unix: 0 }, { text: "  ", at_unix: 5 }]) {
      expect(toldSince(row(told), null), JSON.stringify(told)).toBeNull();
    }
  });
});

describe("toldStep", () => {
  const r = (sid: string, text: string, at: number): ToldReading => ({ sid, text, at, termId: sid, title: sid, project: "p" });

  it("the first reading is a baseline, then every other line is fresh once", () => {
    const first = toldStep(null, [r("a", "one", 1)]);
    expect(first.fresh).toEqual([]);
    const second = toldStep(first.seen, [r("a", "one", 1), r("b", "new", 1)]);
    expect(second.fresh.map((f) => f.text)).toEqual(["new"]);
    // Gone for one reading, back as it was; and another line within the same second.
    const gone = toldStep(second.seen, []);
    expect(toldStep(gone.seen, [r("a", "one", 1)]).fresh).toEqual([]);
    expect(toldStep(gone.seen, [r("a", "two", 1)]).fresh.map((f) => f.text)).toEqual(["two"]);
  });
});
