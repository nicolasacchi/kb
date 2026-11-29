import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, fixtureCard, TERM_ID } from "./fixtures/fake-tap.mjs";

// BINDFIX - a brand-new terminal has no session and no capture. The queue and the
// board are per PROJECT (the terminal's own folder), so both work at once; the
// tabs that truly need a capture say so with a StateCard, and nothing is a red
// error. A second case: a restart-time `session_hint` is shown as a labelled
// guess ("linked by folder") and still never feeds a write. Synthetic data only.
// CHROMIUM desktop only.

const PROJECT = "synthetic"; // the fake terminal's cwd is /synthetic
const HINT_SID = "spec-hint-session";

interface Item {
  id: string;
  text: string;
  created_at: number;
  done_at: number | null;
}

const termRow = (over: Record<string, unknown>) => ({
  id: TERM_ID,
  harness: "omp",
  cwd: `/${PROJECT}`,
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
  session_hint: null,
  state: null,
  blocked: false,
  ...over,
});

const post = (seq: number, kind: string, over: Record<string, unknown> = {}) => ({
  seq,
  id: `p${seq}`,
  kind,
  line: `synthetic ${kind} ${seq}`,
  who: { origin: "agent", harness: "omp", session_short: "zzzz", tag: "omp/zzzz" },
  age_secs: 60,
  tier: "whole",
  marks: 0,
  pinned: false,
  contested: false,
  body: null,
  marks_by: [],
  has_sketch: false,
  ...over,
});

async function mockWorld(page: Page, rowOver: Record<string, unknown>, hint: boolean): Promise<{ writes: string[] }> {
  const writes: string[] = [];
  // Later routes win: the row has no verified session (maybe a hint), and the card is
  // a 404 (no session at all) or a live-only card (a hinted session with no capture).
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.continue();
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ terms: [termRow(rowOver)] }) });
  });
  await page.route("**/api/sessions/*/card", (route) => {
    if (!hint) return route.fulfill({ status: 404, contentType: "application/json", body: "{}" });
    const card = fixtureCard();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        ...card,
        session_id: HINT_SID,
        kb: "",
        artifact_id: "",
        capture_pending: true,
        summary: { ...card.summary, available: false, project_slug: PROJECT },
      }),
    });
  });
  await page.route(new RegExp(`/api/sessions/${HINT_SID}$`), (route) => route.fulfill({ status: 404, contentType: "application/json", body: "{}" }));
  await page.route("**/api/sessions/*/view*", (route) => route.fulfill({ status: 404, contentType: "application/json", body: "{}" }));

  const items: Item[] = [];
  let rev = 0;
  const list = () => ({ project: PROJECT, rev, items: items.map((i, order) => ({ ...i, order })) });
  await page.route(new RegExp(`/api/term-prompts/${PROJECT}(/q_[0-9a-f]+)?$`), async (route) => {
    const req = route.request();
    const reply = (status: number, body: unknown) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });
    if (req.method() === "GET") return reply(200, list());
    writes.push(`${req.method()} ${req.url()} ${req.postData() ?? ""}`);
    if (req.method() === "POST") {
      const body = (req.postDataJSON() ?? {}) as { text?: string };
      items.push({ id: `q_${String(items.length + 1).padStart(12, "0")}`, text: String(body.text).trim(), created_at: 1, done_at: null });
      rev += 1;
      return reply(201, list());
    }
    const id = new URL(req.url()).pathname.split("/").pop();
    const it = items.find((i) => i.id === id);
    const body = (req.postDataJSON() ?? {}) as { done?: boolean };
    if (it && typeof body.done === "boolean") it.done_at = body.done ? 9 : null;
    rev += 1;
    return reply(200, list());
  });
  await page.route(new RegExp(`/api/slates/${PROJECT}\\?view=board`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        slug: PROJECT,
        head_seq: 3,
        topics: [],
        folded_found_idea: 0,
        sections: {
          now: [],
          warn: [],
          hand: [],
          ask: [post(3, "ask", { line: "synthetic question for the operator", to: "you" })],
          take: [post(2, "take")],
          found_idea: [],
          tried: [],
        },
      }),
    }),
  );
  return { writes };
}

function watchErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(`pageerror: ${e.message}`));
  page.on("console", (m) => {
    // The browser logs every 4xx resource load as an error line; the 404s here are the designed answers.
    if (m.type() === "error" && !m.text().includes("Failed to load resource")) errors.push(m.text());
  });
  return errors;
}

const degraded = (page: Page) => page.locator('[data-kb-state-kind="degraded"]');

test.describe("BINDFIX no-session terminal", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("queue and board work from the folder; capture-only tabs say so; no error anywhere", async ({ page }) => {
    const errors = watchErrors(page);
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true });
    await mockWorld(page, {}, false);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);

    // Now: not linked, queue usable.
    await page.locator('[data-testid="term-tab-now"]').click();
    await expect(page.locator('[data-testid="now-queue-body"]')).toBeVisible({ timeout: 20_000 });
    await expect(page.getByText("Not linked to a session yet")).toBeVisible();
    await page.locator('[data-testid="queue-input"]').fill("first synthetic prompt");
    await page.locator('[data-testid="queue-add"]').click();
    await expect(page.locator('[data-testid="queue-text"]')).toHaveText(["first synthetic prompt"]);
    await page.locator('[data-testid="queue-send"]').first().click();
    await expect(page.locator('[data-testid="queue-done"] summary')).toHaveText("Done (1)");
    const pastes = (stats.drive as { op: string }[]).filter((d) => d.op === "paste");
    expect(pastes).toHaveLength(1);
    await expect(degraded(page)).toHaveCount(0);

    // Board: the project board from the terminal's folder; no per-session section.
    await page.locator('[data-testid="term-tab-board"]').click();
    await expect(page.locator('[data-testid="board-ask"]')).toHaveCount(1);
    await expect(page.locator('[data-testid="board-sec-mine"]')).toHaveCount(0);
    await expect(degraded(page)).toHaveCount(0);

    // Conversation and Knowledge: designed empty states.
    await page.locator('[data-testid="term-tab-conversation"]').click();
    await expect(page.locator('[data-testid="conv-rail"]').getByText("No session linked yet")).toBeVisible();
    await page.locator('[data-testid="term-tab-knowledge"]').click();
    await expect(page.locator('[data-testid="kn-state-injected-empty"]')).toContainText("No session linked yet");
    await expect(degraded(page)).toHaveCount(0);
    await expect(page.locator('[data-testid="binding-presumed"]')).toHaveCount(0);
    expect(errors).toEqual([]);
  });

  test("a hint-only row shows the linked-by-folder label and still works from the folder", async ({ page }) => {
    const viewReads: string[] = [];
    page.on("request", (r) => {
      if (/\/api\/sessions\/[^/]+\/view/.test(r.url())) viewReads.push(r.url());
    });
    await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true });
    const { writes } = await mockWorld(page, { session_hint: { session_id: HINT_SID, via: "cwd" } }, true);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator('[data-testid="binding-presumed"]').first()).toBeVisible({ timeout: 20_000 });

    await page.locator('[data-testid="term-tab-now"]').click();
    await expect(page.locator('[data-testid="binding-caption"]').first()).toBeVisible();
    await expect(page.locator('[data-testid="now-queue-body"]')).toBeVisible();
    await page.locator('[data-testid="queue-input"]').fill("hinted synthetic prompt");
    await page.locator('[data-testid="queue-add"]').click();
    await expect(page.locator('[data-testid="queue-text"]')).toHaveText(["hinted synthetic prompt"]);
    expect(writes.every((w) => !w.includes(HINT_SID))).toBe(true);

    await page.locator('[data-testid="term-tab-board"]').click();
    await expect(page.locator('[data-testid="board-ask"]')).toHaveCount(1);
    await expect(page.locator('[data-testid="board-mine-pending"]')).toHaveText("Appears after the first capture");
    await expect(degraded(page)).toHaveCount(0);

    // Conversation of a capture-pending binding: designed empty state, and /view is never fetched.
    await page.locator('[data-testid="term-tab-conversation"]').click();
    await expect(page.locator('[data-testid="conv-rail"]').getByText("Appears after the first capture")).toBeVisible();
    await expect(degraded(page)).toHaveCount(0);
    expect(viewReads).toEqual([]);
  });
});
