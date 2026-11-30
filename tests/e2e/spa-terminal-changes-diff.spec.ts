import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// CHGDIFF — per-file diff in the Changes tab. The diff route is stubbed; the session
// detail, files, commits, kbs and kb-code lane routes are mocked (synthetic
// rows only). CHROMIUM desktop only.

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

const NOW = Math.floor(Date.now() / 1000);

async function mockSession(page: Page, state: { commits: unknown[] }, codeUrl: string | null): Promise<void> {
  await page.route("**/api/kbs", (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify([
        { name: "mem", path: "/synthetic", doc_count: 1, last_index_at: null, code_url: codeUrl },
      ]),
    }),
  );
  await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        id: "synthetic",
        kb: "mem",
        artifact_id: "synthetic",
        session_id: SID,
        started_at: NOW - 900,
        ended_at: NOW - 120,
        source_relative: "sessions/synthetic-changes.html",
        memory_ids: [],
        segment_chain: [],
        continued_in: [],
        checks: [{ label: "tests", cmd: "just ci", runners: [], outcome: "pass", text: "passed", after_last_edit: true }],
        evidence: {
          verdict: "verified",
          phrase: "Verified: tests passed after the last edit",
          checks_total: 1,
          checks_after_edit: 1,
          edits_ignored: 0,
          uncommitted: false,
        },
      }),
    }),
  );
  await page.route(`**/api/sessions/${SID}/files`, (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        files: [
          { path: "src/alpha.ts", basename: "alpha.ts", action: "edit", in_corpus: false, via_subagent: false },
          { path: "docs/beta.md", basename: "beta.md", action: "write", in_corpus: false, via_subagent: true },
          { path: "src/gamma.ts", basename: "gamma.ts", action: "read", in_corpus: false, via_subagent: false },
        ],
      }),
    }),
  );
  await page.route(`**/api/sessions/${SID}/commits`, (route) =>
    route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ commits: state.commits }) }),
  );
  await page.route("**/api/session-card?*", (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        schema: "kbc-session-card/1",
        sid: SID,
        now_unix: NOW,
        commits: {
          available: true,
          total: 1,
          shown: 1,
          truncated: false,
          items: [{ repo: "synthetic", sha: "abc1234def5678", visible: true, confidence: "exact", via: "trailer", attributed_here: true }],
        },
      }),
    }),
  );
}

const COMMITS = [
  { kind: "commit", sha: "abc1234def5678", subject: "synthetic first commit", resolved: true, trailers: [] },
  { kind: "commit", sha: "fedcba9876543", subject: "synthetic second commit", resolved: false, trailers: [] },
];


const DIFF = [
  "diff --git a/src/alpha.ts b/src/alpha.ts",
  "index 111..222 100644",
  "--- a/src/alpha.ts",
  "+++ b/src/alpha.ts",
  "@@ -1,2 +1,2 @@",
  " keep",
  "-removed line",
  "+added line",
  "",
].join("\n");

async function stubDiff(page: Page, answer: { status?: number; body: unknown }, seen: string[]): Promise<void> {
  await page.route("**/api/terms/*/diff*", (route) => {
    seen.push(route.request().url());
    return route.fulfill({
      status: answer.status ?? 200,
      contentType: "application/json",
      body: JSON.stringify(answer.body),
    });
  });
}

test.describe("CHGDIFF per-file diff", () => {
  test("expanding an edited file shows add/del lines; collapsing stops requests", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await mockSession(page, { commits: [] }, null);
    const seen: string[] = [];
    await stubDiff(page, { body: { state: "diff", diff: DIFF, bytes: DIFF.length, truncated: false } }, seen);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-changes"]').click();
    await expect(page.locator('[data-testid="changes-dir"]')).toHaveCount(2, { timeout: 20_000 });
    // Collapsed: toggles exist (edited rows only), nothing was asked for.
    await expect(page.locator('[data-testid="changes-diff-toggle"]')).toHaveCount(2);
    expect(seen).toHaveLength(0);

    const toggle = page.locator('[data-testid="changes-diff-toggle"]', { hasText: "alpha.ts" });
    await toggle.focus();
    await page.keyboard.press("Enter");
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    const body = page.locator('[data-testid="changes-diff"]');
    await expect(body).toHaveCount(1);
    await expect(body.locator(".kb-chgdiff__line--add")).toHaveText("+added line");
    await expect(body.locator(".kb-chgdiff__line--del")).toHaveText("-removed line");
    await expect(page.locator('[data-testid="changes-diff-stats"]')).toHaveText("+1 -1");
    expect(seen).toHaveLength(1);
    expect(seen[0]).toContain("path=src%2Falpha.ts");

    await page.keyboard.press("Enter");
    await expect(body).toHaveCount(0);
    expect(seen).toHaveLength(1);
  });

  test("a runner that predates the op shows the update card", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await mockSession(page, { commits: [] }, null);
    const seen: string[] = [];
    await stubDiff(page, { body: { state: "runner-too-old", bytes: 0, truncated: false } }, seen);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-changes"]').click();
    await page.locator('[data-testid="changes-diff-toggle"]', { hasText: "alpha.ts" }).click({ timeout: 20_000 });
    await expect(page.locator('[data-testid="changes-diff"]')).toContainText("Update the host runner");
    await expect(page.locator('[data-testid="changes-diff-lines"]')).toHaveCount(0);
  });
});
