import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// BPH-S3 -- "Pause to free memory" in the SPA, against route mocks (the daemon side is S1/S2's own tests):
// the three hub groups, a warn-window row with Keep, Resume landing on the SAME URL, the out-of-memory
// row, the Show only strip and queue. CHROMIUM desktop, fake tap for the one live terminal.

const PAUSED_ID = "t-e2e-paused";
const KILLED_ID = "t-e2e-killed";
const WARN_ID = "t-e2e-warn";
const NOW = Math.floor(Date.now() / 1000);
const id = (t: string) => `[data-testid="${t}"]`;

function row(termId: string, o: Record<string, unknown> = {}) {
  return {
    id: termId,
    harness: "claude",
    cwd: "/synthetic",
    started_unix: 1760000000,
    resume_sid: null,
    pane_pid: 1,
    cols: 120,
    rows: 40,
    bracket_paste_flag: false,
    pane_dead: false,
    exit_code: null,
    grid_owner: null,
    conf_version: 1,
    anchor_pid: null,
    stale: false,
    session_id: null,
    state: "waiting",
    blocked: false,
    ...o,
  };
}

const pausedFact = {
  reason: "paused_memory",
  by: "policy",
  at_unix: NOW - 600,
  idle_secs: 7800,
  freed_bytes_est: 4.5 * 1024 ** 3,
  resume: { available: true, harness: "claude", cwd: "/synthetic", resume_sid: "sid-paused" },
};
const killedFact = {
  reason: "oom_kill",
  by: "host",
  at_unix: NOW - 300,
  memory: { peak_bytes: 6.1 * 1024 ** 3, anon_bytes: 6 * 1024 ** 3, swap_bytes: 0 },
  resume: { available: true, harness: "claude", cwd: "/synthetic", resume_sid: "sid-killed" },
};

function memory(o: Record<string, unknown> = {}) {
  return {
    mode: "dry_run",
    state: "calm",
    brake: false,
    nothing_idle: false,
    psi_full_avg10: 0,
    swap_pct: 5,
    mem_available_bytes: 18 * 1024 ** 3,
    mem_total_bytes: 62 * 1024 ** 3,
    sessions: 3,
    candidates: [{ id: WARN_ID, idle_secs: 2820, anon_bytes: 3.1 * 1024 ** 3, status: "eligible" }],
    last_acts: [],
    would_pause_7d: 2,
    ...o,
  };
}

interface Fake {
  pausedLive: boolean;
  posts: string[];
}

async function install(page: Page, mem: unknown): Promise<Fake> {
  const fake: Fake = { pausedLive: false, posts: [] };
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const terms = [
      row(TERM_ID),
      row(WARN_ID, { pausing: { deadline_unix: NOW + 40, by: "policy" } }),
      fake.pausedLive ? row(PAUSED_ID, { session_id: "sid-paused" }) : row(PAUSED_ID, { pane_dead: true, ended: pausedFact }),
      row(KILLED_ID, { pane_dead: true, ended: killedFact }),
    ];
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ terms }) });
  });
  await page.route("**/api/terms/memory", (route) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(mem) }));
  await page.route(`**/api/terms/${PAUSED_ID}/resume`, (route) => {
    fake.posts.push("resume");
    fake.pausedLive = true;
    return route.fulfill({ status: 200, contentType: "application/json", body: "{}" });
  });
  await page.route(`**/api/terms/${WARN_ID}/keep`, (route) => {
    fake.posts.push(route.request().method() + " keep");
    return route.fulfill({ status: 200, contentType: "application/json", body: "{}" });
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
    await expect(paused).toContainText("freed about 4.5 GB");
    const killed = page.locator(id("hub-killed"));
    await expect(killed.locator("summary")).toContainText("Stopped by the out-of-memory killer (1)");
    await expect(killed).toContainText("was using 6.1 GB");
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

test.describe("BPH-S3 ended card", () => {
  test("Resume lands on the same URL and swaps the card for the terminal", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    const fake = await install(page, memory());
    await page.goto(`${BASE}/terminals/${PAUSED_ID}`);
    await expect(page.locator(id("pause-card"))).toContainText("Paused to free memory", { timeout: 20_000 });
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
