import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// SEARCH - one text in all terminals and in the past conversations, from the Terminals page: the
// answer grouped by terminal, a hit that opens its terminal with its Find on the match, a past
// conversation that opens at its turn or goes on in the launcher, the text in no address and no
// storage, and the phone's field behind an icon. The daemon's answers are fake; the text is synthetic.

const OTHER = "t-e2e-other";
const TEXT = "synthetic needle";
const id = (t: string): string => `[data-testid="${t}"]`;

function row(termId: string, o: Record<string, unknown> = {}) {
  return {
    id: termId,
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

const FOUND = {
  terms: [
    {
      id: TERM_ID,
      hits: [
        { text: `<b>${TEXT}</b> ${"long line ".repeat(18)}`, from_end: 0 },
        { text: "Synthetic Needle earlier", from_end: 120 },
      ],
      more: true,
    },
    { id: OTHER, hits: [{ text: `another ${TEXT}`, from_end: 7 }], more: false },
  ],
  searched: 2,
  skipped: 1,
};

const PAST = {
  schema: "kb-term-search-past/1",
  sessions: [
    {
      session_id: "synthetic-past",
      kb: "synthetic",
      title: `A synthetic conversation with ${"a long title ".repeat(8)}`,
      project: "synthetic",
      harness: "codex",
      ended_unix: 1760000000,
      open_term: null,
      lines: [
        { turn: "t-0a1b2c3d4e5f", role: "user", text: `where is the ${TEXT} ${"long line ".repeat(18)}` },
        { turn: "t-111111111111", role: "tool", text: "Synthetic Needle in a file" },
      ],
    },
    {
      session_id: "synthetic-open",
      kb: "synthetic",
      title: "One that runs",
      project: null,
      harness: "omp",
      ended_unix: 1760000000,
      open_term: OTHER,
      lines: [],
    },
  ],
  more: true,
  partial: true,
};

/**
 * Two listed terminals, and the search answered with `status` and `body`; the requests it got. The past
 * conversations answer `PAST`.
 */
async function setup(page: Page, status: number, body: unknown): Promise<unknown[]> {
  const asked: unknown[] = [];
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ terms: [row(TERM_ID), row(OTHER, { harness: "claude", cwd: "/synthetic/other" })] }),
    });
  });
  await page.route("**/api/terms/search", (route) => {
    asked.push(route.request().postDataJSON());
    return route.fulfill({
      status,
      contentType: status === 200 ? "application/json" : "application/problem+json",
      body: JSON.stringify(body),
    });
  });
  await page.route("**/api/terms/search/past", (route) =>
    route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(PAST) }),
  );
  await page.goto(`${BASE}/terminals`);
  await expect(page.locator(id("hub-row"))).toHaveCount(2, { timeout: 20_000 });
  return asked;
}

test.describe("SEARCH all terminals", () => {
  test("Enter searches, a hit opens its terminal with Find on the match, and the text is written down nowhere", async ({ page }) => {
    const asked = await setup(page, 200, FOUND);
    const field = page.locator(id("hub-search-input"));
    await field.fill(TEXT);
    expect(asked).toEqual([]);
    await field.press("Enter");
    await expect(page.locator(id("hub-search-note"))).toHaveText("Found in 2 terminals. Not finished: 1 terminal not searched.");
    expect(asked).toEqual([{ text: TEXT }]);
    const group = page.locator(`${id("hub-search-term")}[data-term="${TERM_ID}"]`);
    await expect(group.locator(id("hub-search-hit"))).toHaveCount(2);
    await expect(group.locator(id("run-badge"))).toHaveAttribute("data-run", "working");
    // The match is marked, in the line's own spelling, and markup in a line is text.
    await expect(group.locator("mark")).toHaveText([TEXT, "Synthetic Needle"]);
    await expect(group.locator("b")).toHaveCount(0);
    await expect(group.locator(id("hub-search-hit")).first()).toContainText(`<b>${TEXT}</b>`);

    await group.locator(id("hub-search-hit")).nth(1).click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await expect(page.locator(id("kb-term-find-input"))).toHaveValue("Synthetic Needle", { timeout: 20_000 });
    const written = await page.evaluate(() => JSON.stringify([location.href, history.state, { ...localStorage }, { ...sessionStorage }]));
    expect(written.toLowerCase()).not.toContain("needle");
  });

  test("a past conversation is marked, goes on in the launcher, and opens at its turn", async ({ page }) => {
    await setup(page, 200, FOUND);
    await page.locator(id("hub-search-input")).fill(TEXT);
    await page.locator(id("hub-search-input")).press("Enter");
    await expect(page.locator(id("hub-past-note"))).toHaveText(
      "Found in 1 past conversation. Not finished: 1 past conversation not read in time. There may be more: only the best matches were read.",
    );
    const [gone, runs] = ["synthetic-past", "synthetic-open"].map((s) => page.locator(`${id("hub-past-session")}[data-session="${s}"]`));
    await expect(gone.locator("mark")).toHaveText([TEXT, "Synthetic Needle"]);
    await expect(runs.locator(id("hub-past-open"))).toHaveAttribute("href", `/terminals/${OTHER}`);
    await expect(runs.locator(id("hub-past-resume"))).toHaveCount(0);

    await gone.locator(id("hub-past-resume")).click();
    await expect(page.locator("dialog[open]")).toBeVisible();
    await expect(page).toHaveURL(/\/terminals$/);
    await page.keyboard.press("Escape");
    await expect(page.locator("dialog[open]")).toHaveCount(0);

    await gone.locator(id("hub-past-line")).first().click();
    await expect(page).toHaveURL(/\/sessions\/synthetic-past#t-0a1b2c3d4e5f$/);
    const written = await page.evaluate(() => JSON.stringify([location.href, history.state, { ...localStorage }, { ...sessionStorage }]));
    expect(written.toLowerCase()).not.toContain("needle");
  });

  test("a host that cannot search says so", async ({ page }) => {
    await setup(page, 409, { type: "urn:kb:errors:terminal-runner-too-old", title: "Conflict", status: 409, detail: "update kb-termd" });
    await page.locator(id("hub-search-input")).fill(TEXT);
    await page.locator(id("hub-search-go")).click();
    await expect(page.locator(id("hub-search-note"))).toHaveText("Search is not supported by this kb-term. Update it on the host.");
    await expect(page.locator(id("hub-search-term"))).toHaveCount(0);
  });

  test("360x640: an icon opens the field, every target is 44 px and a long line stays inside the page", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await setup(page, 200, FOUND);
    await expect(page.locator(id("hub-search"))).toHaveCount(0);
    const toggle = page.locator(id("hub-search-toggle"));
    await toggle.click();
    const field = page.locator(id("hub-search-input"));
    await expect(field).toBeFocused();
    await field.fill(TEXT);
    await field.press("Enter");
    await expect(page.locator(id("hub-search-hit"))).toHaveCount(3);
    await expect(page.locator(id("hub-past-line"))).toHaveCount(2);
    const past = ["hub-past-title", "hub-past-resume", "hub-past-open", "hub-past-line"];
    for (const sel of ["hub-search-toggle", "hub-search-input", "hub-search-go", "hub-search-hit", ...past]) {
      for (const box of await page.locator(id(sel)).evaluateAll((els) => els.map((e) => e.getBoundingClientRect().toJSON() as DOMRect))) {
        expect(box.height, `${sel} height`).toBeGreaterThanOrEqual(43.5);
        expect(box.width, `${sel} width`).toBeGreaterThanOrEqual(43.5);
        expect(box.right, `${sel} right edge`).toBeLessThanOrEqual(360.5);
      }
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(360);
    await page.locator(id("hub-search-hit")).first().click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
  });
});
