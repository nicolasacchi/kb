import { test, expect, type APIRequestContext } from "@playwright/test";
import { BASE } from "./helpers";
import { cleanupStalePhone2, seedPhone2 } from "./fixtures/phone2-fixtures";

// MAINRED - the phone2 seed writes real daemon state in a file's beforeAll and removes it in its
// afterAll. A worker that dies mid-file (a failed test restarts it) never runs that afterAll, and the
// next file then measures pages with one extra session, slate post and list row. `seedPhone2` now
// removes every leftover set first; this spec abandons a seed (no cleanupPhone2) and asserts
// `cleanupStalePhone2` returns sessions, slates and lists to what they were. No browser, API only.

type Counts = { sessions: number; slates: number; lists: number };

/** The phone2 session rows still listed, for the failure message. */
async function leftoverSessions(request: APIRequestContext): Promise<string> {
  const s = (await (await request.get(`${BASE}/api/sessions`)).json()) as { sessions?: { session_id: string; kb: string; artifact_id: string; child_count?: number }[] };
  return JSON.stringify((s.sessions ?? []).filter((x) => x.session_id.startsWith("phone2-")));
}

async function counts(request: APIRequestContext): Promise<Counts> {
  const s = (await (await request.get(`${BASE}/api/sessions`)).json()) as { sessions?: { session_id: string }[] };
  const sl = (await (await request.get(`${BASE}/api/slates`)).json()) as { slug: string }[];
  const li = (await (await request.get(`${BASE}/api/lists?include_archived=true`)).json()) as { lists?: { title: string }[] };
  return {
    sessions: (s.sessions ?? []).filter((x) => x.session_id.startsWith("phone2-")).length,
    slates: sl.filter((x) => x.slug.startsWith("phone2-probe-")).length,
    lists: (li.lists ?? []).filter((x) => x.title.startsWith("phone2 probe list ")).length,
  };
}

test("a seed abandoned by a dead worker is removed by cleanupStalePhone2", async ({ request }) => {
  const log = await cleanupStalePhone2(request);
  expect(await counts(request), `nothing left over before the seed (cleanup: ${log.join("; ")}; still listed: ${await leftoverSessions(request)})`).toEqual({ sessions: 0, slates: 0, lists: 0 });

  const seed = await seedPhone2(request);
  expect(seed.missing, "the seed itself must be complete for this check to mean anything").toEqual([]);
  const seeded = await counts(request);
  expect(seeded.sessions, "the abandoned seed is visible").toBeGreaterThanOrEqual(1);
  expect(seeded.slates).toBeGreaterThanOrEqual(1);
  expect(seeded.lists).toBeGreaterThanOrEqual(1);

  // The dead worker never ran cleanupPhone2(seed). A later seed's first step is this:
  await cleanupStalePhone2(request);
  expect(await counts(request)).toEqual({ sessions: 0, slates: 0, lists: 0 });
});

test("seedPhone2 itself removes a set left by another worker (different tag) and leaves exactly one", async ({ request }) => {
  await cleanupStalePhone2(request);
  // A list a dead worker with another tag left behind: the seed's own first step must remove it.
  const stale = await request.post(`${BASE}/api/kb/canon/lists`, { data: { title: "phone2 probe list zzdeadworker" } });
  expect(stale.status(), "the stale list is planted").toBeLessThan(300);
  expect((await counts(request)).lists).toBe(1);

  const seed = await seedPhone2(request);
  try {
    expect(seed.missing).toEqual([]);
    const after = await counts(request);
    expect(after.lists, "the stale list is gone; only this seed's list remains").toBe(1);
    expect(after.slates, "one slate").toBe(1);
    expect(after.sessions, "one parent plus its child, no leftovers").toBeLessThanOrEqual(1);
  } finally {
    await cleanupStalePhone2(request);
  }
});
