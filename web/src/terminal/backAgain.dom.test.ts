// @vitest-environment jsdom
// When the page's own traffic says that the daemon answers again.

import { QueryClient } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AggregatedStatus } from "../api/sse";
import { onBackAgain, outcomeOf, startBackAgain } from "./backAgain";

type Phase = AggregatedStatus["daemons"][number]["phase"];
const heard = vi.fn();
let client: QueryClient;
let say: (phase: Phase, url?: string) => void;
let stops: Array<() => void>;

beforeEach(() => {
  heard.mockReset();
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  let tell: (s: AggregatedStatus) => void = () => {};
  const stop = startBackAgain(client, {
    subscribe: (fn) => {
      tell = fn;
      return () => undefined;
    },
  });
  const daemons = new Map<string, Phase>();
  say = (phase, url = window.location.origin) => {
    daemons.set(url, phase);
    tell({ daemons: [...daemons].map(([u, p]) => ({ url: u, phase: p })) } as unknown as AggregatedStatus);
  };
  stops = [stop, onBackAgain(heard)];
});
afterEach(() => {
  for (const stop of stops) stop();
  client.clear();
});

const read = (answer: () => unknown): Promise<unknown> =>
  client.fetchQuery({ queryKey: ["r"], queryFn: async () => answer(), staleTime: 0 }).catch(() => undefined);
const fails = (e: unknown) => (): never => {
  throw e;
};

describe("onBackAgain", () => {
  it("the event stream is back: once", () => {
    say("disconnected");
    expect(heard).not.toHaveBeenCalled();
    say("idle");
    expect(heard).toHaveBeenCalledTimes(1);
    say("idle");
    expect(heard).toHaveBeenCalledTimes(1);
  });

  it("a stream that was never away says nothing, nor does another daemon's", () => {
    say("idle");
    say("indexing");
    say("disconnected", "http://other.test");
    say("idle", "http://other.test");
    expect(heard).not.toHaveBeenCalled();
  });

  it("a request gets an answer after one that got none: once", async () => {
    await read(() => 1);
    expect(heard).not.toHaveBeenCalled();
    await read(fails(new TypeError("Failed to fetch")));
    await read(fails(Object.assign(new Error("bad gateway"), { status: 502 })));
    expect(heard).not.toHaveBeenCalled();
    await read(() => 1);
    await read(() => 1);
    expect(heard).toHaveBeenCalledTimes(1);
  });

  it("what the page writes into the cache itself is no answer", async () => {
    await read(fails(new TypeError("Failed to fetch")));
    client.setQueryData(["other"], 1);
    expect(heard).not.toHaveBeenCalled();
  });
});

it("outcomeOf: a refusal is an answer, a gateway without a daemon is none, a read given up is neither", () => {
  expect(outcomeOf({ status: 404 })).toBe("up");
  expect(outcomeOf({ status: 503 })).toBe("down");
  expect(outcomeOf(new TypeError("x"))).toBe("down");
  expect(outcomeOf({ status: 0 })).toBeNull();
  expect(outcomeOf(new DOMException("x", "AbortError"))).toBeNull();
});
