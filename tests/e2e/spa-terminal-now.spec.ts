import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// RAILNOW - the Now tab (first tab of the terminal's right panel). The live
// status and the session card are mocked with synthetic values; unblocking the
// mocked row must remove the needs-you section and the badge on the next
// live-status poll. TERMUI: for a verified session the tab leads with the
// session pulse (the same facts as graphics, each block saying how fresh it
// is), and the rail's 44 px mini strip carries the tab's badge and the jump to
// the request. CHROMIUM desktop only.

const T0 = Math.floor(Date.now() / 1000);

function liveRow(blocked: boolean) {
  return {
    session_id: SID,
    harness: "claude",
    holder: "agent",
    state: "working",
    source: "hook",
    confidence: "observed",
    since_unix: T0 - 120,
    since_secs: 120,
    resume: "claude -r synthetic",
    blocked,
    ...(blocked ? { blocked_tool: "Bash", blocked_since_unix: T0 - 90, detail_reason: "synthetic permission prompt" } : {}),
    last_tool: "Edit",
    last_tool_at: T0 - 20,
    status: { model: "claude-opus-4-8", context_pct: 41 },
  };
}

const card = {
  schema: "kb-session-card/1",
  session_id: SID,
  outcome: { available: true, last_assistant_text: "synthetic final answer", verdict: "not_extracted", checks: [], not_committed: null },
  children: { available: true, total: 1 },
  stats: {
    available: true,
    model: "claude-opus-4-8",
    stats: {
      input_tokens: 1000, output_tokens: 2000, cache_read_tokens: 3000, cache_write_tokens: 400, cache_hit_ratio: 0.75,
      turns: 2, tool_calls: 5, assistant_messages: 4, usage_conflicts: 0, usage_schema_unknown: 0,
      context_tokens: 50000, cost_usd: null,
      time: { wall_secs: 600, active_secs: 300, turns_timed: 2, turn_mean_secs: 30, turn_median_secs: 30, turn_max_secs: 40, turn_source: "timestamps", wait_secs: null, wait_gaps: 0, wait_median_secs: null, wait_gaps_excluded: 0, pending_ask: false, clock_regressions: 0 },
    },
  },
};

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

test.describe("RAILNOW Now tab", () => {
  test("is the first tab; a blocked row shows needs-you and badge 1; unblocking removes both", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    const state = { blocked: true, livePaths: [] as string[] };
    await page.route("**/api/sessions/live-status", (route) =>
      route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ sessions: [liveRow(state.blocked)] }) }),
    );
    await page.route(new RegExp(`/api/sessions/${SID}/card$`), (route) =>
      route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(card) }),
    );
    page.on("request", (r) => {
      if (/\/api\/sessions\/[^/]+\/live/.test(r.url())) state.livePaths.push(r.url());
    });

    await page.goto(`${BASE}/term/${TERM_ID}`);
    const tab = page.locator('[data-testid="term-tab-now"]');
    await expect(page.getByRole("tab").first()).toHaveAttribute("data-testid", "term-tab-now");
    await expect(tab.locator(".kb-panel__badge")).toHaveText("1", { timeout: 20_000 });
    await tab.click();

    await expect(page.locator('[data-testid="now-sec-needs"]')).toBeVisible();
    const asked = page.locator('[data-testid="now-sec-needs"]');
    await expect(asked.locator('[data-testid="perm-says"]')).toContainText("Claude wants to run a command");
    await expect(asked).toContainText("Claude says: synthetic permission prompt");
    // It is answered in the terminal beside it: the card has no answers here.
    await expect(asked.locator(".kb-perm__answer")).toHaveCount(0);
    await expect(page.locator('[data-testid="now-last-tool"]')).toContainText("Edit");
    await expect(page.locator('[data-testid="now-answer"]')).toHaveText("synthetic final answer");
    await expect(page.locator('[data-stat="context"]')).toContainText("41%");
    await expect(page.locator('[data-stat="cost"]')).toHaveCount(0);
    // PQUI filled the seam: the queue section is visible (unbound caption here).
    await expect(page.locator('[data-testid="now-queue"]')).toBeVisible();

    // TERMUI: the pulse leads the tab, above the sections (which are unchanged). One block per fact that
    // was reported, none for a fact that was not (no cost here), every block with its freshness line.
    const pulse = page.locator('[data-testid="now-pulse"]');
    await expect(pulse).toBeVisible();
    await expect(pulse).toHaveAccessibleName("Session pulse");
    await expect(page.locator('[data-testid="pulse-empty"]')).toHaveCount(0);
    // Both boxes in one read: the tab still grows while its facts arrive.
    await expect
      .poll(() =>
        page.evaluate(() => {
          const box = (id: string) => document.querySelector(`[data-testid="${id}"]`)!.getBoundingClientRect();
          return box("now-pulse").bottom - box("now-sec-needs").top;
        }),
        { message: "the pulse sits above the first section" },
      )
      .toBeLessThanOrEqual(0.5);
    await expect(pulse.locator('[data-testid="pulse-context"] h3')).toHaveText("Context 41%");
    await expect(pulse.locator('[data-testid="pulse-cost"]')).toHaveCount(0);
    await expect(pulse.locator('[data-testid="pulse-time"] h3')).toHaveText("Time split");
    await expect(pulse.locator('[data-testid="pulse-tokens"]')).toContainText("Cache hit");
    await expect(pulse.locator('[data-testid="pulse-tokens"] [data-testid="pulse-meter-cache_hit"]')).toContainText("75%");
    await expect(pulse.locator('[data-testid="pulse-turns-counts"]')).toHaveText("2 turns · 5 tool calls");
    for (const block of ["context", "time", "tokens", "turns"]) {
      await expect(pulse.locator(`[data-testid="pulse-fresh-${block}"]`), `${block} says how fresh it is`).not.toBeEmpty();
    }

    state.blocked = false;
    await expect(tab.locator(".kb-panel__badge")).toHaveCount(0, { timeout: 25_000 });
    await expect(page.locator('[data-testid="now-sec-needs"]')).toHaveCount(0);
    expect(state.livePaths).toEqual([]);
  });

  // TERMUI: the rail shrunk to its strip still says the terminal needs you: the Now icon carries the tab's
  // badge, and the state block is the way to the request. No capture has this one: it is in the terminal, so the
  // keyboard goes there and the rail stays the strip it is (ASKBAR).
  test("mini strip: the Now icon carries the badge and the needs-you state gives the keyboard to the terminal", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.route("**/api/sessions/live-status", (route) =>
      route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ sessions: [liveRow(true)] }) }),
    );
    await page.route(new RegExp(`/api/sessions/${SID}/card$`), (route) =>
      route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(card) }),
    );
    await page.addInitScript(() => {
      window.localStorage.setItem("kb-term-rail-open", "1");
      window.localStorage.setItem("kb-term-rail-mini", "1");
    });
    await page.goto(`${BASE}/term/${TERM_ID}`);
    const shell = page.locator('[data-testid="term-shell"]');
    await expect(shell).toHaveAttribute("data-rail", "mini", { timeout: 20_000 });
    // No tab body is mounted: the Now sections are not in the page.
    await expect(page.locator('[data-testid="now-sec-needs"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="now-pulse"]')).toHaveCount(0);
    const now = page.locator('[data-testid="mini-tab-now"]');
    await expect(page.locator('[data-testid="mini-badge-now"]')).toHaveText("1", { timeout: 20_000 });
    await expect(now).toHaveAttribute("aria-label", "Open Now, 1 pending");
    await expect(page.locator('[data-testid="mini-badge-conversation"]')).toHaveCount(0);
    const state = page.locator('button[data-testid="mini-state"]');
    await expect(state).toHaveAttribute("data-run", "needs");
    await expect(state).toHaveAccessibleName(/^Go to the request: needs you/);
    await expect(page.locator('[data-testid="mini-context"]')).toContainText("41");

    await state.click();
    await expect(page.locator(".xterm-helper-textarea")).toBeFocused();
    await expect(shell).toHaveAttribute("data-rail", "mini");
    await now.click();
    await expect(shell).toHaveAttribute("data-rail", "open");
    // The Now tab of the full rail shows the same count the icon did.
    await expect(page.locator('[data-testid="term-tab-now"] .kb-panel__badge')).toHaveText("1");
  });

  test("one line says how many agents the last save has and opens their tab; no children or live request", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    const seen: string[] = [];
    page.on("request", (r) => {
      if (/\/api\/sessions\/[^/]+\/(children|live)/.test(r.url())) seen.push(r.url());
    });
    await page.route("**/api/sessions/live-status", (route) =>
      route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ sessions: [liveRow(false)] }) }),
    );
    const kid = (n: number, over: Record<string, unknown>) => ({
      session_id: `synthetic-kid-${n}`, display_name: `synthetic agent ${n}`, started_at: T0 - 500 + n, ended_at: T0 - 100,
      harness: "claude", files_edited_count: 1, tool_calls: 3 + n, error_count: 0, ...over,
    });
    const withKids = { ...card, children: { available: true, total: 2, items: [kid(1, { error_count: 2 }), kid(2, { ended_at: 0 })] } };
    await page.route(new RegExp(`/api/sessions/${SID}/card$`), (route) =>
      route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(withKids) }),
    );
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-now"]').click();
    const line = page.locator('[data-testid="now-rail"] [data-testid="agents-line"]');
    await expect(line).toHaveText("Agents: 2 in the last save", { timeout: 20_000 });
    await expect(page.locator('[data-testid="now-rail"]')).not.toContainText("Subagents");
    await line.click();
    await expect(page.locator('[data-testid="term-tab-agents"]')).toHaveAttribute("aria-selected", "true");
    await expect(page.locator('[data-testid="agents-last-save"]')).toContainText("From the last save");
    await page.locator('[data-testid="agents-last-save"] [data-testid="convview-subagents-head"]').click();
    await expect(page.locator('[data-testid="agents-last-save"] [data-testid="convview-subagent-name"]')).toHaveText(["synthetic agent 1", "synthetic agent 2"]);
    expect(seen).toEqual([]);
  });
});
