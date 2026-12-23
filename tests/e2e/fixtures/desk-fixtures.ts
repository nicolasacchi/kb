import { expect, type BrowserContext, type Page } from "@playwright/test";

// DESKUI unit DK-U0p - seeded data for the desktop layout probe. Everything is a `page.route` intercept
// of the endpoint a hook reads (nothing is written to the daemon), so each seed is stateless apart from
// the page it is installed on; every seed returns a teardown that removes its routes. The response
// shapes are the generated wire types under web/src/api/generated/ (LiveStatusRow, InboxResponse,
// CorkboardResponse, DeskResponse in api/desk.ts, TagSummary, FacetsResponse) and `/api/terms` rows as
// spa-terminals-hub.spec.ts writes them.

export type Teardown = () => Promise<void>;

const json = (body: unknown) => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });

async function route(page: Page, pattern: string, handler: Parameters<Page["route"]>[1]): Promise<Teardown> {
  await page.route(pattern, handler);
  return async () => {
    await page.unroute(pattern, handler).catch(() => undefined);
  };
}

// ---------------------------------------------------------------- identity (long name, new build, terminal admission)

export type IdentityPatch = { user?: string; build_sha?: string; terminal_admitted?: boolean };

/**
 * ONE intercept of `/api/identity` for the page: the real answer with `patch` merged over it. `set`
 * changes the patch for the NEXT read (the new-build seed flips `build_sha` after load). Several
 * seeds must go through this one handler: a second `page.route` on the same URL would see the
 * daemon's answer, not the first handler's.
 */
export async function installIdentity(
  page: Page,
  initial: IdentityPatch = {},
): Promise<{ set: (p: IdentityPatch) => void; teardown: Teardown }> {
  const patch: IdentityPatch = { ...initial };
  const teardown = await route(page, "**/api/identity", async (r) => {
    // The context may go offline or close while this is in flight (the banners seed does exactly
    // that): `res.json()` then throws "Response has been disposed". Fall back to the daemon's own
    // answer instead of failing the test from inside a route handler.
    try {
      const res = await r.fetch();
      const j = (await res.json()) as Record<string, unknown>;
      await r.fulfill({ response: res, json: { ...j, ...patch } });
    } catch {
      await r.fallback().catch(() => undefined);
    }
  });
  return { set: (p) => Object.assign(patch, p), teardown };
}

/** A 44-character operator name, for the Spine identity chip. */
export const LONG_USER = "an-operator-with-a-very-long-name-1234567890";

export async function seedLongIdentity(page: Page): Promise<{ set: (p: IdentityPatch) => void; teardown: Teardown }> {
  return installIdentity(page, { user: LONG_USER });
}

// ---------------------------------------------------------------- the four Spine chips

const NOW = 1_760_000_000;

function liveRow(id: string, o: Record<string, unknown>): Record<string, unknown> {
  return {
    session_id: id,
    harness: "claude",
    holder: "human",
    state: "waiting",
    source: "hook",
    confidence: "observed",
    since_unix: NOW - 600,
    since_secs: 600,
    resume: `claude -r ${id}`,
    blocked: false,
    ...o,
  };
}

/** The selectors the four chips render with (Header.tsx: AnchorPill, InboxPill, WaitingChip, DeskPill). */
export const CHIP_SELECTORS = [".kb-anchor", ".kb-inbox", '[data-testid="header-waiting"]', '[data-testid="header-desk"]'];

/**
 * Seed the four attention chips: waiting (`/api/sessions/live-status`, one blocked and two waiting
 * rows, so the chip is the wide `N blocked . M waiting` form), inbox (`/api/inbox`), desk (`/api/desk`)
 * and the corkboard anchors (`/api/anchors`, the AnchorPill's source). Call BEFORE `goto`.
 */
export async function seedAllChips(page: Page): Promise<Teardown> {
  const downs = await Promise.all([
    route(page, "**/api/sessions/live-status*", (r) =>
      r.fulfill(
        json({
          sessions: [
            liveRow("desk-chip-1", { state: "working", holder: "agent", blocked: true, blocked_tool: "Bash", blocked_since_unix: NOW - 300 }),
            liveRow("desk-chip-2", {}),
            liveRow("desk-chip-3", { since_unix: NOW - 1200, since_secs: 1200 }),
          ],
        }),
      ),
    ),
    route(page, "**/api/inbox*", (r) =>
      r.fulfill(
        json({
          total_open: 12,
          items: [
            {
              kb: "canon",
              artifact_id: "desk-chip-art",
              source_relative: "kitchen-sink.html",
              title: "Kitchen sink",
              comment_id: "desk-chip-c1",
              excerpt: "a seeded open comment",
              author: "you",
              reply_count: 0,
              anchor: "file",
              stale: false,
              created_at: NOW - 3600,
              updated_at: NOW - 3600,
            },
          ],
        }),
      ),
    ),
    route(page, "**/api/desk*", (r) =>
      r.fulfill(
        json({
          attention: 7,
          items: [
            {
              kb: "canon",
              id: "desk-chip-item",
              source_relative: "kitchen-sink.html",
              title: "Kitchen sink",
              updated_unix: NOW - 100,
              comments_open: 1,
              comments_total: 1,
              read_state: "unread",
              changed_since_read: false,
            },
          ],
        }),
      ),
    ),
    route(page, "**/api/anchors", (r) =>
      r.request().method() === "GET"
        ? r.fulfill(
            json({
              anchors: [
                { kb: "canon", artifact_id: "desk-chip-a1", created_at: NOW - 900, title: "Kitchen sink", source_relative: "kitchen-sink.html", folder: "" },
                { kb: "canon", artifact_id: "desk-chip-a2", created_at: NOW - 800, title: "Another", source_relative: "another.html", folder: "" },
              ],
            }),
          )
        : r.fallback(),
    ),
  ]);
  return async () => {
    for (const d of downs) await d();
  };
}

/**
 * The quiet Spine: every chip's source answers empty, so no chip renders and the Spine row of a
 * baseline does not depend on what earlier specs left in the shared daemon (open comments, pins).
 * Call BEFORE `goto`. Stateless apart from the page.
 */
export async function seedNoChips(page: Page): Promise<Teardown> {
  const downs = await Promise.all([
    route(page, "**/api/sessions/live-status*", (r) => r.fulfill(json({ sessions: [] }))),
    route(page, "**/api/inbox*", (r) => r.fulfill(json({ items: [], total_open: 0 }))),
    route(page, "**/api/desk*", (r) => r.fulfill(json({ items: [], attention: 0 }))),
    route(page, "**/api/anchors", (r) => (r.request().method() === "GET" ? r.fulfill(json({ anchors: [] })) : r.fallback())),
  ]);
  return async () => {
    for (const d of downs) await d();
  };
}

/** Wait until every seeded chip renders; resolves to how many are visible (4 when all seeded). */
export async function visibleChips(page: Page): Promise<number> {
  let n = 0;
  for (const sel of CHIP_SELECTORS) if (await page.locator(sel).first().isVisible().catch(() => false)) n += 1;
  return n;
}

export async function expectAllChips(page: Page): Promise<void> {
  for (const sel of CHIP_SELECTORS) await expect(page.locator(sel).first(), `chip ${sel}`).toBeVisible({ timeout: 20_000 });
}

// ---------------------------------------------------------------- banners

export const NEW_SHA = "feedfacefeedfacefeedfacefeedfacefeedface";

/**
 * Show BOTH banners on a page already loaded through `installIdentity` (so `ident.set` can change the
 * build sha). New build: flip the daemon's sha, fire the bfcache-restore trigger and wait for the two
 * settle reads (`useNewBuild` needs two agreeing answers 2 s apart). Daemon down: take the context
 * offline once the page has connected, past the banner's 3 s grace. Returns a teardown that brings
 * the network back. A banner that does not show leaves its region `null` (the presence spec says so).
 */
export async function withBanners(
  page: Page,
  context: BrowserContext,
  ident: { set: (p: IdentityPatch) => void },
): Promise<Teardown> {
  ident.set({ build_sha: NEW_SHA });
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true })));
  await page.locator('[data-testid="new-build-notice"]').waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
  // Offline, not a `**/api/events*` abort: an already-open stream is only lost when the connection is. The
  // page must run `?sse=direct` (the in-tab core), where a persisted pageshow tears the stream down and
  // reconnects it: with the network gone that reconnect fails, the phase goes `disconnected` and the banner
  // follows after its grace. The caller restores the network; the context is per test.
  await context.setOffline(true);
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true })));
  await page.locator(".kb-daemon-down").waitFor({ state: "visible", timeout: 15_000 }).catch(() => undefined);
  return async () => {
    await context.setOffline(false);
  };
}

// ---------------------------------------------------------------- many tags

/** `n` tag rows for `/api/kb/<kb>/tags` (TagSummary) and a facets answer with a few buckets. */
export async function seedManyTags(page: Page, n = 60): Promise<Teardown> {
  const tags = Array.from({ length: n }, (_, i) => ({ name: `desk-probe-tag-${String(i).padStart(2, "0")}`, count: n - i, color_seed: i }));
  const downs = [
    await route(page, "**/api/kb/*/tags*", (r) => r.fulfill(json(tags))),
    await route(page, "**/api/kb/*/facets*", (r) =>
      r.fulfill(
        json({
          categories: Array.from({ length: 12 }, (_, i) => ({ value: `desk-category-${i}`, count: 12 - i })),
          statuses: [{ value: "open", count: 3 }],
          severities: [],
        }),
      ),
    ),
  ];
  return async () => {
    for (const d of downs) await d();
  };
}

// ---------------------------------------------------------------- terminals

export function termRow(id: string, o: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id,
    harness: "omp",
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
    state: "working",
    blocked: false,
    ...o,
  };
}

/**
 * The terminal list with `n` rows (the first is `firstId`, so the fake terminal page still resolves).
 * Projects: every fourth row shares ONE long-named project and every other row has a project of its own; at
 * the sizes the probe seeds (n <= 20) the ended rows (every seventh) each sit alone in theirs. The hub groups
 * by project, so the probe counts its groups and its drawn rows from this shape: change it here and there together.
 */
export async function seedTerminals(page: Page, n: number, firstId = "t-e2e"): Promise<Teardown> {
  const harnesses = ["omp", "claude", "codex"];
  const terms = Array.from({ length: n }, (_, i) =>
    termRow(i === 0 ? firstId : `t-desk-${i}`, {
      harness: harnesses[i % harnesses.length],
      cwd: i % 4 === 3 ? "/synthetic/project-with-a-long-name-for-the-desktop-hub" : `/synthetic/p${i}`,
      blocked: i % 5 === 4,
      pane_dead: i % 7 === 6,
    }),
  );
  return route(page, "**/api/terms", (r) => (r.request().method() !== "GET" ? r.fallback() : r.fulfill(json({ terms }))));
}
