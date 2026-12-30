// Which notices of the service worker are closed, against a real cache and a fake registration.

import { QueryClient } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LIVE_SESSIONS_KEY } from "../../lib/liveSessionsKey";

const worker = vi.hoisted(() => ({ shown: [] as unknown[] }));
vi.mock("./notifySupport", () => ({ findSwRegistration: async () => ({ getNotifications: async () => worker.shown }) }));

import { closeAnswered } from "./workerNotices";

let qc: QueryClient;
const read = (live: number | null, terms: number | null): void => {
  qc = new QueryClient();
  if (live !== null) qc.setQueryData(LIVE_SESSIONS_KEY, [], { updatedAt: live });
  if (terms !== null) qc.setQueryData(["terms"], [], { updatedAt: terms });
};
/** Whether a notice with this data is closed, where "a" asks and "b" does not. */
const closes = async (data: unknown): Promise<boolean> => {
  const close = vi.fn();
  worker.shown = [{ data, close }];
  await closeAnswered(qc, { asking: new Set(["a"]), terms: new Set(["a", "b"]) });
  return close.mock.calls.length > 0;
};

beforeEach(() => read(1_000, 500));
afterEach(() => qc.clear());

describe("closeAnswered", () => {
  it("closes a question that is over, and only a question", async () => {
    expect(await closes({ kind: "asks", term: "b", at: 900 })).toBe(true);
    expect(await closes({ kind: "asks", term: "a", at: 900 })).toBe(false);
    expect(await closes({ kind: "finished", term: "b", at: 900 })).toBe(false);
    expect(await closes({ term: "b", at: 900 })).toBe(false);
    expect(await closes(null)).toBe(false);
  });

  it("keeps one that is newer than the rows, or that does not say when it came", async () => {
    expect(await closes({ kind: "asks", term: "b", at: 1_001 })).toBe(false);
    expect(await closes({ kind: "asks", term: "b" })).toBe(false);
  });

  it("a terminal that is not in the list: the list must be newer too", async () => {
    expect(await closes({ kind: "asks", term: "new", at: 900 })).toBe(false);
    expect(await closes({ kind: "asks", term: "gone", at: 400 })).toBe(true);
  });

  it("closes nothing before the rows were read", async () => {
    read(null, 2_000);
    expect(await closes({ kind: "asks", term: "b", at: 900 })).toBe(false);
  });
});
