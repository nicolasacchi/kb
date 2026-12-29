import { test, expect, type Page } from "./test";
import { spawn, type ChildProcess } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { BASE as SHARED_BASE, e2ePort } from "./helpers";

// GSPA1 - the Guests board end to end. A daemon of its own (port 4743) with `[guest]` enabled and one corpus in its
// ceiling: the SPA, the identity and the first test's overview are REAL (no key exists, so the board says so with the
// real ceiling in the issue command). The only corpus is also the default `/capture` destination, which the tier
// refuses unless the operator acknowledges it, so the config does (`acknowledge_capture_corpora`): without it the
// ceiling is empty and the issue command prints placeholder names. The richer states (a live key, a paused one, a log with a search) are fulfilled
// with SYNTHETIC fixtures through `page.route`, the way the Dispatch board's spec does it, and the pause POST flips
// the synthetic overview the way the daemon would. One test runs on the SHARED daemon, where the tier is off: no
// Guests link anywhere and no request to /api/guest from any page but /guests.
//
// A daemon of its own, not the shared one: turning the tier on there would move every other spec's DOM. Named
// `zzz-` like the other specs that add state the rest never expect.

const REPO_ROOT = resolve(__dirname, "..", "..");
const KB_SERVER_BIN = resolve(REPO_ROOT, "target", "fast", "kb-server");
const SPA_DIST = resolve(REPO_ROOT, "web", "dist");
const PORT = e2ePort(4743);
const BASE = `http://127.0.0.1:${PORT}`;
const DAEMON = "guests-e2e";

let proc: ChildProcess | null = null;

async function waitForDaemon(timeoutMs: number): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const r = await fetch(`${BASE}/api/identity`);
      if (r.ok) return true;
    } catch {
      // not up yet
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  return false;
}

test.beforeAll(async () => {
  const tmp = mkdtempSync(join(tmpdir(), "kb-guests-e2e-"));
  const source = join(tmp, "corpus");
  mkdirSync(source, { recursive: true });
  writeFileSync(join(source, "seed.md"), "# seed\n\none doc\n", "utf-8");
  const cfg = join(tmp, "kb.toml");
  writeFileSync(
    cfg,
    `[daemon]
name = "${DAEMON}"

[server]
addr = "127.0.0.1:${PORT}"

[defaults]
disable_embedder_fallback = true

[guest]
enabled = true
hostname = "guest.example.com"
corpora = ["demo"]
acknowledge_capture_corpora = ["demo"]

[kb.demo]
path = "${source}"
`,
    "utf-8",
  );
  mkdirSync(join(tmp, "state", DAEMON), { recursive: true });
  mkdirSync(join(tmp, "config"), { recursive: true });
  mkdirSync(join(tmp, "cache"), { recursive: true });
  proc = spawn(KB_SERVER_BIN, ["--config", cfg], {
    env: { ...process.env, KB_HOME: tmp, KB_SPA_DIST: SPA_DIST, RUST_LOG: "warn" },
    stdio: "ignore",
  });
  const ok = await waitForDaemon(30_000);
  if (!ok) {
    proc.kill("SIGTERM");
    throw new Error(`guests daemon on :${PORT} never came up`);
  }
});

test.afterAll(() => {
  proc?.kill("SIGTERM");
  proc = null;
});

async function settle(page: Page, concrete = page.locator("#root > *").first()) {
  // Not "networkidle": the SPA keeps an SSE stream open, so the network never idles. A concrete element of the page,
  // then fonts and two animation frames, then a short beat for the identity read the doors wait on.
  await concrete.waitFor({ state: "attached" });
  await page.evaluate(() => document.fonts.ready);
  await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
  await page.waitForTimeout(500);
}

// ---- synthetic fixtures for the routed tests ----

const nowSecs = () => Math.floor(Date.now() / 1000);

function grant(now: number, id: string, label: string, over: Record<string, unknown> = {}) {
  return {
    id,
    label,
    created: now - 3 * 86400,
    expires: now + 12 * 86400 + 3600,
    state: "live",
    paused: null,
    effective_paused: false,
    drop: false,
    kbs: { granted: ["demo", "private"], effective: ["demo"], blocked: ["private"] },
    last_call_at: now - 180,
    stats24h: { calls: 9, reads: 4, searches: 3, lists: 2, refusals: 1, throttled: 0, bytes_out: 40960, distinct_docs: 4 },
    budget: { bytes: { cap: 16777216, used: 40960 }, docs: { cap: 200, used: 4 } },
    networks: [{ net: "203.0.113.0/24", first_at: now - 86400, last_at: now - 180 }],
    pending_drops: 0,
    ...over,
  };
}

function overview(now: number, pausedAll: boolean, withSessions = false) {
  return {
    state: "mounted",
    problems: [],
    hostname: "guest.example.com",
    ceiling: ["demo", "private"],
    blocked: [{ kb: "private", why: "personal corpus" }],
    drops: { enabled: false, why_not: "[guest] drops is off" },
    // GSESSUI: only a daemon that has the feature sends these; the default board is the older daemon's.
    ...(withSessions ? { sessions: { enabled: true, projects: ["alpha", "beta"] } } : {}),
    store: { ok: true, why: null },
    paused_all: pausedAll ? { at: now, by: "operator", via: "spa", why: "manual" } : null,
    ledger_unreadable: null,
    pending_drops: 0,
    head_seq: { acts: 2, access: 3 },
    log_floor_at: now - 2 * 86400,
    preauth: { failures: 0, throttled: 0, dead_presentations: 0, since: now - 3600 },
    edge_warning: false,
    budget_built: true,
    grants: [
      grant(now, "abcd1234", "acme-bot", withSessions ? { sessions: true } : {}),
      grant(now, "beef0001", "old-bot", {
        state: "expired",
        expires: now - 86400,
        last_call_at: null,
        stats24h: { calls: 0, reads: 0, searches: 0, lists: 0, refusals: 0, throttled: 0, bytes_out: 0, distinct_docs: 0 },
        networks: [],
      }),
    ],
  };
}

async function seed(page: Page, withSessions = false) {
  // Taken before the page opens. The page counts ages from a clock it reads when it mounts and then every 15 s, so
  // an age counted from the moment of the answer could be a second short, and "3 min ago" read "2 min ago".
  const now = nowSecs();
  let pausedAll = false;
  const posts: { path: string; intent: string | undefined; origin: string | undefined }[] = [];
  await page.route(
    (u) => u.pathname === "/api/guest" || u.pathname === "/api/guest/log" || u.pathname === "/api/guest/pause" || u.pathname === "/api/guest/resume",
    async (route) => {
      const req = route.request();
      const path = new URL(req.url()).pathname;
      const json = (body: unknown) => route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
      if (req.method() === "POST") {
        // allHeaders(), not headers(): the latter leaves out some security headers, Origin among them.
        const h = await req.allHeaders();
        posts.push({ path, intent: h["x-kb-intent"], origin: h["origin"] });
        pausedAll = path === "/api/guest/pause";
        return json({ changed: true, grant: "*", seq: 9 });
      }
      if (path === "/api/guest") return json(overview(now, pausedAll, withSessions));
      const sessionRows = withSessions
        ? [{ seq: 4, at: now - 30, grant: "abcd1234", verb: "session", net: "203.0.113.0/24", bytes_out: 2048, status: 200, doc: "0123456789abcdef", rel: "alpha" }]
        : [];
      return json({
        kind: "access",
        rows: [
          ...sessionRows,
          { seq: 3, at: now - 60, grant: "abcd1234", verb: "search", net: "203.0.113.0/24", bytes_out: 900, status: 200, kb: "demo", q: "release <b>notes</b>", hits: 2 },
          { seq: 2, at: now - 120, grant: "abcd1234", verb: "read", net: "203.0.113.0/24", bytes_out: 4096, status: 200, kb: "demo", doc: "d1", rel: "notes.md" },
          { seq: 1, at: now - 180, grant: "abcd1234", verb: "read", net: "203.0.113.0/24", bytes_out: 4096, status: 200, kb: "demo", doc: "d1", rel: "notes.md" },
        ],
        next_cursor: null,
        head_seq: withSessions ? 4 : 3,
        log_floor_at: now - 2 * 86400,
        text_included: true,
      });
    },
  );
  return { posts };
}

test.describe("the Guests board", () => {
  test("the Worklog head links to it, and on the real daemon with no keys it says so with the real ceiling", async ({ page }) => {
    await page.goto(`${BASE}/sessions`);
    const link = page.getByTestId("sessions-guests-link");
    await expect(link).toBeVisible();
    await link.click();
    await expect(page).toHaveURL(/\/guests$/);
    await expect(page.getByTestId("guests-board")).toBeVisible();
    await expect(page.getByTestId("guests-state")).toContainText("guest.example.com");
    await expect(page.getByText("No keys yet")).toBeVisible();
    await expect(page.locator("code", { hasText: "kb guest issue --label <name> --kb demo" })).toBeVisible();
  });

  test("a key's card carries the four blocks, the query is plain text, and reads of one document fold", async ({ page }) => {
    await seed(page);
    await page.goto(`${BASE}/guests`);
    const card = page.locator('[data-testid="guests-card"][data-grant-id="abcd1234"]');
    await expect(card).toBeVisible();
    for (const h of ["CAN REACH", "DID", "LEFT THIS MACHINE", "ENDS"]) {
      await expect(card.getByRole("heading", { name: h, level: 4 })).toBeVisible();
    }
    await expect(card.locator("s", { hasText: "private" })).toBeVisible();
    await expect(card.getByTestId("guests-last-call")).toContainText("last call 3 min ago");
    await expect(card.getByText("kb guest revoke abcd1234")).toBeVisible();
    // The ended key is below the live one and has no Pause or Resume.
    const cards = page.getByTestId("guests-card");
    await expect(cards).toHaveCount(2);
    await expect(cards.nth(1)).toHaveAttribute("data-grant-id", "beef0001");
    await expect(cards.nth(1).getByTestId("guests-pause")).toHaveCount(0);
    // The activity: the query is text, never markup; the two reads are one row.
    // The quotation marks are drawn by the stylesheet, outside the text node.
    await expect(page.getByTestId("guests-quote")).toHaveText("release <b>notes</b>");
    await expect(page.locator(".kb-guests b")).toHaveCount(0);
    await expect(page.locator('[data-testid="guests-call"][data-count="2"]')).toHaveCount(1);
    await expect(page.getByTestId("guests-floor")).toContainText("The log reaches back to");
    expect((await page.locator("body").innerText()).toLowerCase()).not.toContain("online");
  });

  test("an older daemon's board says nothing about sessions", async ({ page }) => {
    await seed(page);
    await page.goto(`${BASE}/guests`);
    await expect(page.getByTestId("guests-card").first()).toBeVisible();
    await expect(page.getByTestId("guests-card-sessions")).toHaveCount(0);
    await expect(page.getByTestId("guests-sessions-tier")).toHaveCount(0);
    await expect(page.getByTestId("guests-session-link")).toHaveCount(0);
  });

  test("a key that may follow sessions says which projects, the tier says it too, and a session row links to its page", async ({ page }) => {
    await seed(page, true);
    await page.goto(`${BASE}/guests`);
    const card = page.locator('[data-testid="guests-card"][data-grant-id="abcd1234"]');
    await expect(card.getByTestId("guests-card-sessions")).toHaveText(
      "Your sessions in progress: alpha, beta. It reads the whole conversation.",
    );
    await expect(page.locator('[data-testid="guests-card"][data-grant-id="beef0001"]').getByTestId("guests-card-sessions")).toHaveCount(0);
    await expect(page.getByTestId("guests-sessions-tier")).toHaveText("Keys may be given your sessions in progress in: alpha, beta.");
    const link = page.getByTestId("guests-session-link");
    await expect(link).toHaveText("alpha 01234567");
    await expect(link).toHaveAttribute("href", "/sessions/0123456789abcdef");
  });

  test("Pause all flips the button and the caption stays; the POST carries the intent header and the browser's own Origin", async ({ page }) => {
    const { posts } = await seed(page);
    await page.goto(`${BASE}/guests`);
    const btn = page.getByTestId("guests-pause-all");
    const caption = page.getByTestId("guests-pause-caption");
    await expect(btn).toHaveText("Pause all");
    await expect(btn).toHaveAttribute("aria-pressed", "false");
    await expect(caption).toHaveText("Stops new calls now. It does not recall what already left.");
    await btn.click();
    await expect(btn).toHaveText("Resume all");
    await expect(btn).toHaveAttribute("aria-pressed", "true");
    await expect(caption).toHaveText("Stops new calls now. It does not recall what already left.");
    expect(posts).toHaveLength(1);
    expect(posts[0].path).toBe("/api/guest/pause");
    expect(posts[0].intent).toBe("guest");
    expect(posts[0].origin).toBe(BASE);
    await expect(page.getByTestId("guests-paused-all")).toContainText("paused by operator");
  });

  test.describe("on a phone", () => {
    test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

    test("the pause button is on the first screen, every control is at least 44 px, and nothing scrolls sideways", async ({ page }) => {
      await seed(page);
      await page.goto(`${BASE}/guests`);
      const pause = page.getByTestId("guests-pause-all");
      await expect(pause).toBeVisible();
      const box = (await pause.boundingBox())!;
      expect(box.y + box.height).toBeLessThanOrEqual(844);
      await expect(page.getByTestId("guests-card").first()).toBeVisible();
      await expect(page.getByTestId("guests-call").first()).toBeVisible();
      const heights = await page.locator(".kb-guests button, .kb-guests select, .kb-guests a, .kb-guests label").evaluateAll((els) =>
        els.map((e) => ({ name: (e.textContent ?? "").trim().slice(0, 24) || e.tagName, h: e.getBoundingClientRect().height })),
      );
      expect(heights.length).toBeGreaterThan(5);
      for (const t of heights) expect(t.h, t.name).toBeGreaterThanOrEqual(43.5);
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
      expect(overflow).toBeLessThanOrEqual(1);
      // The four blocks stack: each starts below the one before it.
      const ys = await page
        .locator('[data-grant-id="abcd1234"] [data-testid^="guests-block-"]')
        .evaluateAll((els) => els.map((e) => e.getBoundingClientRect().top));
      expect(ys).toHaveLength(4);
      for (let i = 1; i < ys.length; i++) expect(ys[i]).toBeGreaterThan(ys[i - 1]);
    });
  });
});

// The shared daemon runs with the guest tier off: nothing of this unit may be in the DOM of an existing page, and no
// page but /guests may ask for /api/guest.
test.describe("tier off on the shared daemon", () => {
  test("no Guests link anywhere, no /api/guest request from other pages, and a deep link says the tier is off", async ({ page }) => {
    const asked: string[] = [];
    page.on("request", (r) => {
      if (new URL(r.url()).pathname.startsWith("/api/guest")) asked.push(r.url());
    });
    for (const path of ["/", "/sessions", "/inbox", "/dispatch", "/settings"]) {
      await page.goto(`${SHARED_BASE}${path}`);
      await settle(page, path === "/sessions" ? page.getByTestId("sessions-view") : undefined);
      await expect(page.getByTestId("sessions-guests-link")).toHaveCount(0);
      await expect(page.getByTestId("navlist-guests")).toHaveCount(0);
      await expect(page.locator('a[href="/guests"]')).toHaveCount(0);
    }
    expect(asked).toEqual([]);
    await page.goto(`${SHARED_BASE}/guests`);
    await expect(page.getByText("The guest tier is off")).toBeVisible();
    await expect(page.locator("body")).toContainText("[guest]");
  });

  test("the More sheet has no Guests row on a phone", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(`${SHARED_BASE}/sessions`);
    await settle(page, page.getByTestId("sessions-view"));
    await expect(page.getByTestId("navlist-guests")).toHaveCount(0);
  });
});
