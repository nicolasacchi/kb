import { test, expect, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// Answer from the list: a terminal that asks is answered in its row of the Terminals page (desktop and phone
// width) and in its hover card, without opening it. The keys go to the terminal that asks, once, with the
// prompt they are for; a prompt that changed gets none. The rows, the prompts and the keys route are synthetic,
// so what the page sends is all that is told here; how the daemon finds a prompt and compares it is in the unit
// tests of `terminal/ask.rs` and `routes/terms.rs`. CHROMIUM desktop project only.

const ASKS = "t-e2e-asks";
const SID = "sid-e2e-asks";
const NAME = "Synthetic release build";

const FIRST = { kind: "permission", tool: "Bash", summary: "cargo test --workspace" };
const SECOND = { kind: "permission", tool: "Bash", summary: "rm -rf build" };
const QUESTION = { kind: "question", question: "Which one?" };
/** What the daemon's read finds on the screen. */
interface Prompt {
  lines: string[];
  token: string;
}
const PROMPT: Prompt = { lines: [" Do you want to proceed?", " \u276f 1. Yes", "   2. No, tell the agent what to do"], token: "e2e1" };
const NEXT: Prompt = { lines: [" Remove the build?", " \u276f 1. Yes", "   2. No"], token: "e2e2" };
/** With options that need every key there is, but for the digits behind "more". */
const FIVE: Prompt = {
  lines: [" Which one?", ...["One", "Two", "Three", "Four", "Five"].map((o, i) => `${i === 0 ? " \u276f" : "  "} ${i + 1}. ${o}`)],
  token: "e2e5",
};
/** Longer than the time in which an answer that has just appeared or changed takes no press. */
const SETTLED = 1_000;

interface Ask {
  request: typeof FIRST | typeof QUESTION;
  since: number;
}
interface Fake {
  /** The prompt on every terminal's screen; null for none. */
  prompt: Prompt | null;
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
  const fake: Fake = { ask: { request: FIRST, since: 1760000100 }, prompt: PROMPT, keys: [], refuse: null };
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
  await page.route("**/api/terms/*/read", (route) => {
    const { prompt } = fake;
    return route.fulfill({ json: { text: ["done", ...(prompt?.lines ?? [])].join("\n"), truncated: false, prompt } });
  });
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

const sent = (keys: string[], prompt: Prompt) => ({ term: ASKS, intent: "terminal", body: { keys, prompt: prompt.token } });
const item = (page: Page, id: string) => page.locator(`[data-testid="hub-item"][data-term="${id}"]`);
/** The screen was read and the answers have stood still: the key can be pressed. */
async function ready(key: Locator, opts: { timeout?: number } = {}): Promise<void> {
  await expect(key).toHaveAttribute("aria-disabled", "false", opts);
  await key.page().waitForTimeout(SETTLED);
}
/** An answer of a permission question: the same words for every program. */
const answer = (page: Page, words: "Allow once" | "Deny") => page.getByRole("button", { name: `${words}, ${NAME}`, exact: true });
const choose = (page: Page, n: number) => page.getByRole("button", { name: new RegExp(`^${n}\\. .*, ${NAME}$`) });

test.describe("answer from the list", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("the row of the Terminals page: the question, its keys, one answer, and the terminal is not opened", async ({ page }) => {
    const fake = await install(page);
    await page.goto(`${BASE}/terminals`);
    const asks = item(page, ASKS);
    await expect(asks.getByRole("group", { name: `Answer ${NAME}` })).toBeVisible({ timeout: 20_000 });
    await expect(asks.locator('[data-testid="answer-question"]')).toContainText("Claude wants to run a command");
    await expect(asks.locator('[data-testid="answer-screen"]')).toContainText("2. No, tell the agent what to do");
    // The other terminal asks nothing.
    await expect(item(page, TERM_ID).locator('[data-testid="term-answer"]')).toHaveCount(0);

    await ready(answer(page, "Allow once"));
    await answer(page, "Allow once").click();
    // The harness has not reported it yet, and the question is off the page: nothing is left to press.
    await expect(asks.locator('[data-testid="term-answer"]')).toHaveCount(0, { timeout: 2_000 });
    fake.ask = null;
    fake.prompt = null;
    expect(fake.keys).toEqual([sent(["1"], PROMPT)]);
    await expect(page).toHaveURL(`${BASE}/terminals`);

    // The keyboard was on the key; it is on the row's link now, which opens the terminal.
    await expect(asks.locator('[data-testid="hub-row"]')).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(`${BASE}/terminals/${ASKS}`);
    expect(fake.keys).toHaveLength(1);
  });

  test("a question that changed meanwhile gets no answer: the page says so and shows the new one", async ({ page }) => {
    const fake = await install(page);
    await page.goto(`${BASE}/terminals`);
    await ready(answer(page, "Allow once"), { timeout: 20_000 });
    fake.refuse = {
      type: "urn:kb:errors:term-prompt-changed",
      detail: "the question changed",
      meanwhile: () => {
        fake.ask = { request: SECOND, since: fake.ask!.since + 60 };
        fake.prompt = NEXT;
      },
    };
    await answer(page, "Allow once").click();
    await expect(page.locator('[data-kb-toast="err"]')).toContainText("The question changed. Nothing was sent. Check it and answer again.");
    await expect(page.locator('[data-testid="answer-screen"]')).toContainText(NEXT.lines[0].trim());
    // The mark of what is hard to undo is that of the new one.
    await expect(page.locator('[data-testid="perm-act"]')).toHaveAttribute("data-act", "delete");
    expect(fake.keys).toEqual([sent(["1"], PROMPT)]);
    // The new question takes its own answer.
    await ready(answer(page, "Deny"));
    await answer(page, "Deny").click();
    await expect.poll(() => fake.keys).toEqual([sent(["1"], PROMPT), sent(["Esc"], NEXT)]);
  });

  test("Enter says which option it takes; with another one marked meanwhile it sends nothing and says so", async ({ page }) => {
    const fake = await install(page, "omp");
    const marking = (label: string): Prompt => ({
      lines: [" Bash: cargo test", ...["Approve", "Approve bash for this session", "Deny"].map((o) => `${o === label ? " \u276f" : "  "} ${o}`)],
      token: `e2e ${label}`,
    });
    fake.prompt = marking("Approve");
    await page.goto(`${BASE}/terminals`);
    const enter = page.locator('[data-testid="answer-Enter"]');
    await expect(enter).toHaveText("Allow once", { timeout: 20_000 });
    await ready(enter);
    // Another device moves the selection; the daemon sees it before it writes the key.
    fake.refuse = {
      type: "urn:kb:errors:term-prompt-changed",
      detail: "the question changed",
      meanwhile: () => {
        fake.prompt = marking("Approve bash for this session");
      },
    };
    await enter.click();
    await expect(page.locator('[data-kb-toast="err"]')).toContainText("The question changed. Nothing was sent. Check it and answer again.");
    await expect(enter).toHaveText("Approve bash for this session");
    expect(fake.keys).toEqual([sent(["Enter"], marking("Approve"))]);
  });

  test("a session that still reports a question the screen does not show any more has no answer keys", async ({ page }) => {
    const fake = await install(page);
    fake.prompt = null;
    await page.goto(`${BASE}/terminals`);
    const asks = item(page, ASKS);
    await expect(asks.locator('[data-testid="answer-note"]')).toHaveText("kb cannot see the question. Look at the terminal.", { timeout: 20_000 });
    await expect(asks.locator('[data-testid="answer-keys"]')).toHaveCount(0);
    expect(fake.keys).toEqual([]);
  });

  test("the hover card: answered with the pointer, while another terminal is open", async ({ page }) => {
    const fake = await install(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await page.locator(`[data-testid="hub-rail-mark"][data-term="${ASKS}"]`).hover();
    const card = page.locator('[data-testid="term-peek"]');
    await expect(card).toHaveAttribute("data-term", ASKS);
    await expect(card.locator('[data-testid="answer-screen"]')).toContainText("1. Yes");
    const one = card.getByRole("button", { name: `Allow once, ${NAME}` });
    await ready(one);
    // The way a hand goes: from the mark onto the card, then to the key.
    const box = (await one.boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2, { steps: 8 });
    await expect(card).toBeVisible();
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    await expect.poll(() => fake.keys).toEqual([sent(["1"], PROMPT)]);
    await expect(card.locator('[data-testid="term-answer"]')).toHaveCount(0, { timeout: 2_000 });
    await expect(page).toHaveURL(`${BASE}/terminals/${TERM_ID}`);
  });
});

test.describe("answer from the list at a phone's width", () => {
  test.use({ viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });

  test("44 px keys under the row, every one in sight; a tap answers and does not open the terminal", async ({ page }) => {
    const fake = await install(page);
    // Not a permission: that one has the card. A question keeps its row of keys.
    fake.ask = { request: QUESTION, since: fake.ask!.since };
    fake.prompt = FIVE;
    await page.goto(`${BASE}/terminals`);
    const asks = item(page, ASKS);
    await ready(choose(page, 2), { timeout: 20_000 });
    const keys = await asks.locator('[data-testid="answer-keys"] button').evaluateAll((els) =>
      els.map((e) => {
        const r = e.getBoundingClientRect();
        return { left: r.left, right: r.right, width: r.width, height: r.height };
      }),
    );
    // Four digits, the rest of them, y, n and Esc: every option has its digit, so there is no Enter.
    expect(keys).toHaveLength(8);
    for (const k of keys) {
      expect(k.left).toBeGreaterThanOrEqual(0);
      expect(k.right).toBeLessThanOrEqual(360);
      expect(k.width).toBeGreaterThanOrEqual(44);
      expect(k.height).toBeGreaterThanOrEqual(44);
    }
    const line = (await asks.locator('[data-testid="answer-keys"]').boundingBox())!;
    const link = (await asks.locator('[data-testid="hub-row"]').boundingBox())!;
    expect(line.y, "under the row").toBeGreaterThanOrEqual(link.y + link.height - 0.5);
    // Nor does the page scroll sideways.
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);

    await choose(page, 2).tap();
    await expect.poll(() => fake.keys).toEqual([sent(["2"], FIVE)]);
    await expect(page).toHaveURL(`${BASE}/terminals`);
  });
});
