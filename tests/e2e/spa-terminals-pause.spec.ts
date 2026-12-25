import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// BPH-S3 -- "Pause to free memory" in the SPA, against route mocks (the daemon side is S1/S2's own tests).
// Every row, memory page and reply the mocks return is BUILT FROM tests/fixtures/terms-pause-v1.json, the golden
// the daemon's own tests build the same rows from, so this suite and the real daemon cannot disagree about shapes.
// CHROMIUM desktop, fake tap for the one live terminal.

type Json = Record<string, unknown>;
interface Golden {
  rows: { name: string; row: Json }[];
  memory: { body: Json };
  replies: { name: string; status: number; body?: Json; problem?: Json }[];
}
const golden = JSON.parse(readFileSync(join(__dirname, "..", "fixtures", "terms-pause-v1.json"), "utf8")) as Golden;
const goldenRow = (name: string): Json => {
  const r = golden.rows.find((x) => x.name === name);
  if (r === undefined) throw new Error(`no golden row ${name}`);
  return structuredClone(r.row);
};
const goldenReply = (name: string): { status: number; body?: Json; problem?: Json } => {
  const r = golden.replies.find((x) => x.name === name);
  if (r === undefined) throw new Error(`no golden reply ${name}`);
  return r;
};

const NOW = Math.floor(Date.now() / 1000);
const id = (t: string) => `[data-testid="${t}"]`;

/** A golden row with its clock moved to now, so the hub's "younger than 24 h" rule holds whenever CI runs. */
function fresh(name: string, o: Json = {}): Json {
  const r = goldenRow(name);
  const ended = r.ended as Json | undefined;
  if (ended !== undefined) ended.at_unix = NOW - 600;
  const pausing = r.pausing as Json | undefined;
  if (pausing !== undefined) pausing.deadline_unix = NOW + 40;
  return { ...r, ...o };
}

const PAUSED_ID = goldenRow("paused_memory_survives_reload").id as string;
const KILLED_ID = goldenRow("oom_kill_resumable").id as string;
const WARN_ID = goldenRow("live_kept_in_warn_window").id as string;
const memory = (o: Json = {}): Json => ({ ...structuredClone(golden.memory.body), mode: "dry_run", state: "calm", ...o });

interface Fake {
  pausedLive: boolean;
  posts: string[];
}

async function install(page: Page, mem: Json): Promise<Fake> {
  const fake: Fake = { pausedLive: false, posts: [] };
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const terms = [
      { ...goldenRow("live_with_memory"), id: TERM_ID },
      fresh("live_kept_in_warn_window", { keep_running: false }),
      fake.pausedLive ? { ...goldenRow("live_with_memory"), id: PAUSED_ID, session_id: "sid-paused" } : fresh("paused_memory_survives_reload"),
      fresh("oom_kill_resumable"),
    ];
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ terms }) });
  });
  await page.route("**/api/terms/memory", (route) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(mem) }));
  await page.route(`**/api/terms/${PAUSED_ID}/resume`, (route) => {
    fake.posts.push("resume");
    fake.pausedLive = true;
    const reply = goldenReply("resume_ok");
    return route.fulfill({ status: reply.status, contentType: "application/json", body: JSON.stringify(reply.body) });
  });
  await page.route(`**/api/terms/${WARN_ID}/keep`, (route) => {
    fake.posts.push(route.request().method() + " keep");
    return route.fulfill({ status: goldenReply("keep_on").status });
  });
  return fake;
}

test.describe("BPH-S3 hub", () => {
  test("paused and killed rows sit in their own groups with the design words", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await install(page, memory());
    await page.goto(`${BASE}/terminals`);
    const paused = page.locator(id("hub-paused"));
    await expect(paused).toHaveCount(1, { timeout: 20_000 });
    await expect(paused.locator("summary")).toContainText("Paused to free memory (1)");
    await expect(paused).toContainText("freed about 1.8 GB");
    const killed = page.locator(id("hub-killed"));
    await expect(killed.locator("summary")).toContainText("Stopped by the out-of-memory killer (1)");
    await expect(killed).toContainText("was using 12.2 GB");
  });

  test("a warn-window row says how long is left and Keep sends the keep call", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const fake = await install(page, memory({ state: "tight", mode: "on" }));
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator(id("hub-pausing")).first()).toContainText(/Pausing in \d+ s to free memory/, { timeout: 20_000 });
    await page.locator(id("hub-keep")).first().click();
    await expect.poll(() => fake.posts).toContain("PUT keep");
  });

  test("Show only: the strip names the mode and the queue lists who would pause next", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await install(page, memory({ state: "tight" }));
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator(id("pause-strip"))).toContainText("Memory is tight · Show only mode, nothing is paused", { timeout: 20_000 });
    await page.locator(id("pause-strip-toggle")).click();
    await expect(page.locator(id("pause-queue"))).toContainText("Next to pause if memory gets tight");
  });
});

test.describe("after a restart of the machine", () => {
  test("the terminals that ran stand on top and come back with one press, one after the other", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const IDS = ["feed0007", "feed0008"];
    const back: string[] = [];
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      const terms = IDS.map((t) =>
        back.includes(t) ? { ...goldenRow("live_with_memory"), id: t, session_id: `sid-${t}` } : fresh("host_restart_ledger_only", { id: t, label: `job ${t}` }),
      );
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ terms }) });
    });
    await page.route("**/api/terms/memory", (route) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(memory()) }));
    await page.route("**/api/terms/*/resume", (route) => {
      back.push(new URL(route.request().url()).pathname.split("/")[3]);
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(goldenReply("resume_ok").body) });
    });
    await page.goto(`${BASE}/terminals`);
    const group = page.locator(id("hub-restarted"));
    await expect(group).toContainText("Running when the machine restarted (2)", { timeout: 20_000 });
    await expect(group).toContainText("job feed0007");
    // Above every project, and not swept up by "Clear completed".
    await expect(page.locator(id("hub-clear-ended"))).toHaveCount(0);
    await group.locator(id("hub-reopen-all")).click();
    await expect.poll(() => [...back].sort()).toEqual(IDS);
    await expect(group).toHaveCount(0);
    await expect(page.locator(id("hub-item"))).toHaveCount(2);
  });
});

test.describe("BPH-S3 ended card", () => {
  test("Resume lands on the same URL and swaps the card for the terminal", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const fake = await install(page, memory());
    await page.goto(`${BASE}/terminals/${PAUSED_ID}`);
    await expect(page.locator(id("pause-card"))).toContainText("Paused to free memory", { timeout: 20_000 });
    // The reload requirement: the row comes from the daemon, so a reload shows the same reason and the same Resume.
    await page.reload();
    await expect(page.locator(id("pause-card"))).toContainText("Paused to free memory", { timeout: 20_000 });
    await expect(page.locator(id("pause-card-resume"))).toBeVisible();
    await page.locator(id("pause-card-resume")).click();
    await expect.poll(() => fake.posts).toContain("resume");
    await expect(page.locator(id("pause-card"))).toHaveCount(0, { timeout: 20_000 });
    expect(new URL(page.url()).pathname).toBe(`/terminals/${PAUSED_ID}`);
  });

  test("an out-of-memory row says what happened and still offers Resume", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await install(page, memory());
    await page.goto(`${BASE}/terminals/${KILLED_ID}`);
    await expect(page.locator(id("pause-card"))).toContainText("Stopped by the out-of-memory killer", { timeout: 20_000 });
    await expect(page.locator(id("pause-card-reason"))).toContainText("The host ran out of memory and chose this session.");
    await expect(page.locator(id("pause-card-resume"))).toBeVisible();
  });
});
