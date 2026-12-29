// TERMPERF — the pre-minted connection ticket: handed out once, only while it
// is still safe to spend, and never the reason a connect fails.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TermsApiError, type TicketResult } from "../api/terms";

const mint = vi.hoisted(() => vi.fn<(termId: string, signal?: AbortSignal) => Promise<TicketResult>>());
vi.mock("../api/terms", async (orig) => ({
  ...(await orig<typeof import("../api/terms")>()),
  mintTicket: mint,
}));

import { __resetTicketStash, mintAhead, mintOrTake, premintTicket, takeTicket } from "./ticketStash";

const ticket = (name: string, expiresIn = 30): TicketResult => ({ ticket: name, expires_in: expiresIn, term: "t" });

/** A mint the test settles by hand. */
function deferred() {
  let resolve: (r: TicketResult) => void = () => {};
  let reject: (e: unknown) => void = () => {};
  const promise = new Promise<TicketResult>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function flush(): Promise<void> {
  for (let i = 0; i < 5; i += 1) await Promise.resolve();
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(1_000_000);
  mint.mockReset();
  __resetTicketStash();
});
afterEach(() => {
  vi.useRealTimers();
});

describe("ticketStash", () => {
  it("a pre-minted ticket is handed out inside its window, without a second request", async () => {
    mint.mockResolvedValueOnce(ticket("A"));
    premintTicket("t1");
    await flush();
    vi.advanceTimersByTime(19_999);
    await expect(takeTicket("t1")).resolves.toEqual(ticket("A"));
    expect(mint).toHaveBeenCalledTimes(1);
    expect(mint).toHaveBeenCalledWith("t1");
  });

  it("is not handed out once less than 10 s of its life is left", async () => {
    mint.mockResolvedValueOnce(ticket("A"));
    premintTicket("t1");
    await flush();
    vi.advanceTimersByTime(20_000);
    expect(takeTicket("t1")).toBeNull();
  });

  it("the window follows a shorter expires_in and never trusts a longer one past 30 s", async () => {
    mint.mockResolvedValueOnce(ticket("short", 12)).mockResolvedValueOnce(ticket("long", 600));
    premintTicket("short");
    premintTicket("long");
    await flush();
    vi.advanceTimersByTime(5_999);
    expect(takeTicket("short")).not.toBeNull();
    vi.advanceTimersByTime(14_001);
    expect(takeTicket("long")).toBeNull();
  });

  it("a short life set by the operator still gives a usable ticket, for half of that life", async () => {
    mint.mockResolvedValueOnce(ticket("A", 10)).mockResolvedValueOnce(ticket("B", 10));
    premintTicket("t1");
    premintTicket("t2");
    await flush();
    vi.advanceTimersByTime(4_999);
    await expect(takeTicket("t1")).resolves.toEqual(ticket("A", 10));
    vi.advanceTimersByTime(1);
    expect(takeTicket("t2")).toBeNull();
  });

  it("a ticket that is already too old when it arrives is never handed out", async () => {
    const a = deferred();
    mint.mockReturnValueOnce(a.promise);
    premintTicket("t1");
    vi.advanceTimersByTime(6_000);
    a.resolve(ticket("A", 10));
    await flush();
    expect(takeTicket("t1")).toBeNull();
  });

  it("the injected clock decides the age", async () => {
    mint.mockResolvedValue(ticket("A"));
    premintTicket("t1");
    await flush();
    expect(takeTicket("t1", () => 1_000_000 + 20_000)).toBeNull();
    premintTicket("t1");
    await flush();
    expect(takeTicket("t1", () => 1_000_000 + 19_999)).not.toBeNull();
  });

  it("is single use: a second take finds nothing", async () => {
    mint.mockResolvedValueOnce(ticket("A"));
    premintTicket("t1");
    await flush();
    expect(takeTicket("t1")).not.toBeNull();
    expect(takeTicket("t1")).toBeNull();
  });

  it("a request still in flight is handed out for 15 s from its start, then not", async () => {
    const a = deferred();
    const b = deferred();
    mint.mockReturnValueOnce(a.promise).mockReturnValueOnce(b.promise);
    premintTicket("t1");
    vi.advanceTimersByTime(14_999);
    const taken = takeTicket("t1");
    a.resolve(ticket("A"));
    await expect(taken).resolves.toEqual(ticket("A"));
    premintTicket("t2");
    vi.advanceTimersByTime(15_000);
    expect(takeTicket("t2")).toBeNull();
  });

  it("concurrent pre-mints of one terminal share one request", async () => {
    const a = deferred();
    mint.mockReturnValueOnce(a.promise);
    premintTicket("t1");
    premintTicket("t1");
    a.resolve(ticket("A"));
    await flush();
    premintTicket("t1");
    expect(mint).toHaveBeenCalledTimes(1);
  });

  it("a pre-mint over an expired entry asks again", async () => {
    mint.mockResolvedValueOnce(ticket("old")).mockResolvedValueOnce(ticket("new"));
    premintTicket("t1");
    await flush();
    vi.advanceTimersByTime(25_000);
    premintTicket("t1");
    await flush();
    await expect(takeTicket("t1")).resolves.toEqual(ticket("new"));
    expect(mint).toHaveBeenCalledTimes(2);
  });

  it("a failed pre-mint clears its entry, so the next one asks again", async () => {
    mint.mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce(ticket("B"));
    premintTicket("t1");
    await flush();
    expect(takeTicket("t1")).toBeNull();
    premintTicket("t1");
    await flush();
    await expect(takeTicket("t1")).resolves.toEqual(ticket("B"));
  });

  it("holds at most 8 terminals: the oldest is dropped", async () => {
    mint.mockImplementation(async (id) => ticket(`ticket-${id}`));
    for (let i = 0; i < 9; i += 1) premintTicket(`t${i}`);
    await flush();
    expect(takeTicket("t0")).toBeNull();
    for (let i = 1; i < 9; i += 1) {
      await expect(takeTicket(`t${i}`)).resolves.toEqual(ticket(`ticket-t${i}`));
    }
  });
});

describe("mintOrTake", () => {
  it("spends the stashed ticket and makes no request of its own", async () => {
    mint.mockResolvedValueOnce(ticket("A"));
    premintTicket("t1");
    await flush();
    await expect(mintOrTake("t1")).resolves.toEqual(ticket("A"));
    expect(mint).toHaveBeenCalledTimes(1);
  });

  it("mints normally, with the caller's signal, when nothing usable is stashed", async () => {
    mint.mockResolvedValueOnce(ticket("fresh"));
    const signal = new AbortController().signal;
    await expect(mintOrTake("t1", signal)).resolves.toEqual(ticket("fresh"));
    expect(mint).toHaveBeenCalledWith("t1", signal);
  });

  it("a stashed mint that fails after it was taken falls back to a new mint", async () => {
    const a = deferred();
    mint.mockReturnValueOnce(a.promise).mockResolvedValueOnce(ticket("fresh"));
    premintTicket("t1");
    const signal = new AbortController().signal;
    const got = mintOrTake("t1", signal);
    a.reject(new Error("offline"));
    await expect(got).resolves.toEqual(ticket("fresh"));
    expect(mint).toHaveBeenCalledTimes(2);
    expect(mint).toHaveBeenLastCalledWith("t1", signal);
  });

  it("when the fallback mint fails too, the caller sees that error", async () => {
    const a = deferred();
    const gone = new Error("terminal disabled");
    mint.mockReturnValueOnce(a.promise).mockRejectedValueOnce(gone);
    premintTicket("t1");
    const got = mintOrTake("t1");
    a.reject(new Error("offline"));
    await expect(got).rejects.toBe(gone);
  });
});

describe("mintAhead", () => {
  it("asks at once, spends that ticket first, and mints for every later connection", async () => {
    mint.mockResolvedValueOnce(ticket("A")).mockResolvedValueOnce(ticket("B"));
    const next = mintAhead("t1");
    expect(mint).toHaveBeenCalledTimes(1);
    await expect(next()).resolves.toEqual(ticket("A"));
    expect(mint).toHaveBeenCalledTimes(1);
    const signal = new AbortController().signal;
    await expect(next(signal)).resolves.toEqual(ticket("B"));
    expect(mint).toHaveBeenLastCalledWith("t1", signal);
  });

  it("uses the ticket a press asked for", async () => {
    mint.mockResolvedValueOnce(ticket("pressed"));
    premintTicket("t1");
    await expect(mintAhead("t1")()).resolves.toEqual(ticket("pressed"));
    expect(mint).toHaveBeenCalledTimes(1);
  });

  it.each(["before", "after"])("a refusal that comes %s the first call is that call's answer, asked once", async (when) => {
    const a = deferred();
    const refused = new TermsApiError(404, null, "terminal disabled");
    mint.mockReturnValueOnce(a.promise).mockResolvedValueOnce(ticket("B"));
    const next = mintAhead("t1");
    if (when === "before") {
      a.reject(refused);
      await flush();
    }
    const got = next();
    if (when === "after") a.reject(refused);
    await expect(got).rejects.toBe(refused);
    expect(mint).toHaveBeenCalledTimes(1);
    await expect(next()).resolves.toEqual(ticket("B"));
  });

  const PASSING: [string, unknown][] = [
    ["no network", new TypeError("Failed to fetch")],
    ["a bad gateway", new TermsApiError(502, null, "502")],
    ["a full ticket table", new TermsApiError(429, null, "429")],
  ];
  describe.each(PASSING)("a request that failed for a passing reason: %s", (_name, error) => {
    it.each(["before", "after"])("%s the first call, that call mints again at once", async (when) => {
      const a = deferred();
      mint.mockReturnValueOnce(a.promise).mockResolvedValueOnce(ticket("B"));
      const next = mintAhead("t1");
      if (when === "before") {
        a.reject(error);
        await flush();
      }
      const signal = new AbortController().signal;
      const got = next(signal);
      if (when === "after") a.reject(error);
      await expect(got).resolves.toEqual(ticket("B"));
      expect(mint).toHaveBeenCalledTimes(2);
      expect(mint).toHaveBeenLastCalledWith("t1", signal);
    });
  });

  it("a ticket that got too old meanwhile is not spent", async () => {
    mint.mockResolvedValueOnce(ticket("old")).mockResolvedValueOnce(ticket("new"));
    const next = mintAhead("t1");
    await flush();
    vi.advanceTimersByTime(20_000);
    await expect(next()).resolves.toEqual(ticket("new"));
  });

  it("two that open one after the other share the ticket: the one that connects spends it, the other never can", async () => {
    mint.mockResolvedValueOnce(ticket("A")).mockResolvedValueOnce(ticket("B"));
    const left = mintAhead("t1");
    const shown = mintAhead("t1");
    expect(mint).toHaveBeenCalledTimes(1);
    await expect(shown()).resolves.toEqual(ticket("A"));
    await expect(left()).resolves.toEqual(ticket("B"));
  });
});
