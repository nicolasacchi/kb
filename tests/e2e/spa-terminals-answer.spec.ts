import { test, expect, type Locator, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// Answer from the list: a terminal that asks is answered in its row of the Terminals page (desktop and phone
// width) and in its hover card, without opening it. The keys go to the terminal that asks, once, with the
// question they are for; a question that changed gets none. The rows, the screens and the keys route are
// synthetic, so what the page sends is all that is told here; the daemon's own compare is in the unit tests of
// `routes/terms.rs`. CHROMIUM desktop project only.

const ASKS = "t-e2e-asks";
const SID = "sid-e2e-asks";
const NAME = "Synthetic release build";

const FIRST = { kind: "permission", tool: "Bash", summary: "cargo test --workspace" };
const SECOND = { kind: "permission", tool: "Bash", summary: "rm -rf build" };
const SCREEN = ["\u2500".repeat(40), " Do you want to proceed?", " \u276f 1. Yes", "   2. No, tell the agent what to do", ""].join("\n");

interface Ask {
  request: typeof FIRST;
  since: number;
}
interface Fake {
  /** The text of every terminal's screen. */
  screen: string;
  /** What the session asks; null for nothing. */
  ask: Ask | null;
  /** Every keys request: whose terminal, and its body. */
  keys: Array<{ term: string; intent: string | undefined; body: unknown }>;
  /**
   * The refusal of the next keys request; 200 without one. `meanwhile` happens as that request arrives, never
   * before: the page reads the rows and the screen by itself, and could otherwise see the change too early.
   */
  refuse: { type: string; detail: string; meanwhile: () => void } | null;
}

function row(id: string, o: Record<string, unknown> = {}) {
  return {
    id,
    harness: "claude",
    cwd: "/synthetic/alpha",
    started_unix: 1760000000,
    resume_sid: null,
    pane_pid: 1,
    cols: 120,
    rows: 40,
    bracket_paste_flag: false,
    pane_dead: false,
    exit_code: null,
    grid_owner: "local:1",
    conf_version: 1,
    anchor_pid: null,
    stale: false,
    session_id: null,
    state: "working",
    blocked: false,
    ...o,
  };
}

async function install(page: Page, harness = "claude"): Promise<Fake> {
  const fake: Fake = { ask: { request: FIRST, since: 1760000100 }, screen: SCREEN, keys: [], refuse: null };
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({ json: { terms: [row(TERM_ID), row(ASKS, { harness, session_id: SID, blocked: fake.ask !== null })] } });
  });
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({
      json: {
        sessions: [
          {
            session_id: SID,
            harness,
            holder: "agent",
            state: "working",
            source: "hook",
            confidence: "observed",
            since_unix: 1760000000,
            since_secs: 10,
            resume: "",
            term: ASKS,
            name: NAME,
            name_source: "native",
            blocked: fake.ask !== null,
            ...(fake.ask === null ? {} : { blocked_since_unix: fake.ask.since, request: fake.ask.request }),
          },
        ],
      },
    }),
  );
  await page.route("**/api/terms/*/read", (route) => route.fulfill({ json: { text: fake.screen, truncated: false } }));
  // Dispatch is off: nothing else answers for the session.
  await page.route(/\/api\/dispatch\?/, (route) => route.fulfill({ status: 404, body: "" }));
  await page.route("**/api/terms/*/keys", (route) => {
    const req = route.request();
    fake.keys.push({
      term: new URL(req.url()).pathname.split("/")[3],
      intent: req.headers()["x-kb-intent"],
      body: req.postDataJSON(),
    });
    const { refuse } = fake;
    fake.refuse = null;
    if (refuse === null) return route.fulfill({ json: {} });
    refuse.meanwhile();
    return route.fulfill({
      status: 409,
      contentType: "application/problem+json",
      body: JSON.stringify({ type: refuse.type, title: "Conflict", detail: refuse.detail }),
    });
  });
  return fake;
}

const sent = (keys: string[], ask: Ask) => ({
  term: ASKS,
  intent: "terminal",
  body: { keys, expect: { session_id: SID, blocked_since_unix: ask.since, request: ask.request } },
});
const item = (page: Page, id: string) => page.locator(`[data-testid="hub-item"][data-term="${id}"]`);
/** The screen was read: the key can be pressed. */
const ready = (key: Locator, opts: { timeout?: number } = {}) => expect(key).toHaveAttribute("aria-disabled", "false", opts);
const choose = (page: Page, n: number) => page.getByRole("button", { name: `Choose ${n}, ${NAME}` });

test.describe("answer from the list", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("the row of the Terminals page: the question, its keys, one answer, and the terminal is not opened", async ({ page }) => {
    const fake = await install(page);
    const first = fake.ask!;
    await page.goto(`${BASE}/terminals`);
    const asks = item(page, ASKS);
    await expect(asks.getByRole("group", { name: `Answer ${NAME}` })).toBeVisible({ timeout: 20_000 });
    await expect(asks.locator('[data-testid="answer-question"]')).toContainText(FIRST.summary);
    await expect(asks.locator('[data-testid="answer-screen"]')).toContainText("2. No, tell the agent what to do");
    // The other terminal asks nothing.
    await expect(item(page, TERM_ID).locator('[data-testid="term-answer"]')).toHaveCount(0);

    await ready(choose(page, 1));
    await choose(page, 1).click();
    await expect(asks.locator('[data-testid="answer-note"]')).toHaveText("Answer sent.");
    // The harness has not reported it yet: another press sends nothing.
    await choose(page, 2).click({ force: true });
    expect(fake.keys).toEqual([sent(["1"], first)]);
    await expect(page).toHaveURL(`${BASE}/terminals`);

    // The keyboard was on the key; once the question is gone it is on the row's link, which opens the terminal.
    fake.ask = null;
    await expect(asks.locator('[data-testid="term-answer"]')).toHaveCount(0, { timeout: 25_000 });
    await expect(asks.locator('[data-testid="hub-row"]')).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(`${BASE}/terminals/${ASKS}`);
    expect(fake.keys).toHaveLength(1);
  });

  test("a question that changed meanwhile gets no answer: the page says so and shows the new one", async ({ page }) => {
    const fake = await install(page);
    await page.goto(`${BASE}/terminals`);
    await ready(choose(page, 1), { timeout: 20_000 });
    const old = fake.ask!;
    const now: Ask = { request: SECOND, since: old.since + 60 };
    fake.refuse = {
      type: "urn:kb:errors:term-prompt-changed",
      detail: "the question changed",
      meanwhile: () => {
        fake.ask = now;
      },
    };
    await choose(page, 1).click();
    await expect(page.locator('[data-kb-toast="err"]')).toContainText("The prompt changed. Check it and answer again.");
    await expect(page.locator('[data-testid="answer-question"]')).toContainText(SECOND.summary);
    expect(fake.keys).toEqual([sent(["1"], old)]);
    // The new question takes its own answer.
    await ready(choose(page, 2));
    await choose(page, 2).click();
    await expect.poll(() => fake.keys).toEqual([sent(["1"], old), sent(["2"], now)]);
  });

  test("Enter says which option it takes; with another one marked meanwhile it sends nothing and says so", async ({ page }) => {
    const fake = await install(page, "omp");
    const ask = fake.ask!;
    fake.screen = " Bash: cargo test\n \u276f Approve\n   Deny\n";
    await page.goto(`${BASE}/terminals`);
    const enter = page.locator('[data-testid="answer-Enter"]');
    await expect(enter).toHaveText("Approve", { timeout: 20_000 });
    await ready(enter);
    // Another device moves the selection; the daemon sees it before it writes the key.
    fake.refuse = {
      type: "urn:kb:errors:term-selection-moved",
      detail: "the selection changed",
      meanwhile: () => {
        fake.screen = " Bash: cargo test\n   Approve\n \u276f Deny\n";
      },
    };
    await enter.click();
    await expect(page.locator('[data-kb-toast="err"]')).toContainText("The selection changed. Check it and answer again.");
    await expect(enter).toHaveText("Deny");
    const named = (marked: string) => {
      const { body, ...rest } = sent(["Enter"], ask);
      return { ...rest, body: { ...body, expect: { ...body.expect, marked } } };
    };
    expect(fake.keys).toEqual([named("Approve")]);
  });

  test("the hover card: answered with the pointer, while another terminal is open", async ({ page }) => {
    const fake = await install(page);
    const first = fake.ask!;
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await page.locator(`[data-testid="hub-rail-mark"][data-term="${ASKS}"]`).hover();
    const card = page.locator('[data-testid="term-peek"]');
    await expect(card).toHaveAttribute("data-term", ASKS);
    await expect(card.locator('[data-testid="term-peek-screen"]')).toContainText("1. Yes");
    const one = card.getByRole("button", { name: `Choose 1, ${NAME}` });
    await ready(one);
    // The way a hand goes: from the mark onto the card, then to the key.
    const box = (await one.boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2, { steps: 8 });
    await expect(card).toBeVisible();
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    await expect.poll(() => fake.keys).toEqual([sent(["1"], first)]);
    await expect(card.locator('[data-testid="answer-note"]')).toHaveText("Answer sent.");
    await expect(page).toHaveURL(`${BASE}/terminals/${TERM_ID}`);
  });
});

test.describe("answer from the list at a phone's width", () => {
  test.use({ viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });

  test("one line of 44 px keys under the row; a tap answers and does not open the terminal", async ({ page }) => {
    const fake = await install(page);
    const first = fake.ask!;
    await page.goto(`${BASE}/terminals`);
    const asks = item(page, ASKS);
    await ready(choose(page, 2), { timeout: 20_000 });
    const keys = await asks.locator('[data-testid="answer-keys"] button').evaluateAll((els) =>
      els.map((e) => {
        const r = e.getBoundingClientRect();
        return { top: Math.round(r.top), width: r.width, height: r.height };
      }),
    );
    // Four digits, the rest of them, y, n and Esc: every option has its digit, so there is no Enter.
    expect(keys).toHaveLength(8);
    expect(new Set(keys.map((k) => k.top)).size, "one line").toBe(1);
    for (const k of keys) {
      expect(k.width).toBeGreaterThanOrEqual(44);
      expect(k.height).toBeGreaterThanOrEqual(44);
    }
    const line = (await asks.locator('[data-testid="answer-keys"]').boundingBox())!;
    const link = (await asks.locator('[data-testid="hub-row"]').boundingBox())!;
    expect(line.y, "under the row").toBeGreaterThanOrEqual(link.y + link.height - 0.5);
    // The line scrolls in itself, never the page.
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);

    await choose(page, 2).tap();
    await expect.poll(() => fake.keys).toEqual([sent(["2"], first)]);
    await expect(page).toHaveURL(`${BASE}/terminals`);
  });
});
