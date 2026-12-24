// GSPA1 - the Guests board's query keys. The overview sits under ["guest"], where the one `guest.updated` arm of the
// SSE bridge reaches it; the activity feed sits under ["guestlog"], deliberately outside it, so a loaded page never
// refetches by itself and a row the operator is reading never moves.
import { describe, expect, it } from "vitest";
import { QueryClient } from "@tanstack/react-query";
import { GUEST_KEY, GUEST_OVERVIEW_KEY, guestLogKey } from "./useGuest";

describe("guest query keys", () => {
  it("invalidating [\"guest\"] marks the overview and never the activity feed", async () => {
    const qc = new QueryClient();
    const feedA = guestLogKey({ kind: "access" });
    const feedB = guestLogKey({ kind: "acts", grant: "abcd1234", verb: "paused" });
    qc.setQueryData(GUEST_OVERVIEW_KEY, { kind: "off" });
    qc.setQueryData(feedA, { pages: [], pageParams: [] });
    qc.setQueryData(feedB, { pages: [], pageParams: [] });
    await qc.invalidateQueries({ queryKey: GUEST_KEY });
    expect(qc.getQueryState(GUEST_OVERVIEW_KEY)?.isInvalidated).toBe(true);
    expect(qc.getQueryState(feedA)?.isInvalidated).toBe(false);
    expect(qc.getQueryState(feedB)?.isInvalidated).toBe(false);
  });

  it("every feed key starts with guestlog, and each filter makes its own key", () => {
    const keys = [
      guestLogKey({ kind: "access" }),
      guestLogKey({ kind: "acts" }),
      guestLogKey({ kind: "access", grant: "abcd1234" }),
      guestLogKey({ kind: "access", verb: "read" }),
      guestLogKey({ kind: "access", status: "4" }),
    ];
    for (const k of keys) expect(k[0]).toBe("guestlog");
    expect(new Set(keys.map((k) => JSON.stringify(k))).size).toBe(keys.length);
  });
});
