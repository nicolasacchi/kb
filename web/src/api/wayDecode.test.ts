import { describe, expect, it } from "vitest";
import { mkWay } from "../lib/sessionWays.testutil";
import { decodeTermRow } from "./terms";
import { decodeWay } from "./wayDecode";

describe("a link on a terminal's row", () => {
  it("is kept as the daemon sent it", () => {
    expect(decodeWay(mkWay())).toEqual(mkWay());
    const row = decodeTermRow({ id: "t1", origin: mkWay(), ways: [mkWay({ session_id: "s-2" }), "junk"], way_count: 2 });
    expect(row?.origin).toEqual(mkWay());
    expect(row?.ways).toHaveLength(1);
    expect(row?.way_count).toBe(2);
  });

  it("of a kind this build has no words for is left out, and so is a count of one", () => {
    expect(decodeWay({ ...mkWay(), kind: "twin" })).toBeNull();
    expect(decodeWay(null)).toBeNull();
    const row = decodeTermRow({ id: "t1", origin: { ...mkWay(), kind: "twin" }, way_count: 1 });
    expect(row).not.toHaveProperty("origin");
    expect(row).not.toHaveProperty("way_count");
  });

  it("a session without an id is not saved, whatever is said, and a number below one is no point", () => {
    const way = decodeWay({ ...mkWay(), session_id: undefined, left_at: { n: 0 } });
    expect(way?.captured).toBe(false);
    expect(way?.left_at).toEqual({});
  });
});
