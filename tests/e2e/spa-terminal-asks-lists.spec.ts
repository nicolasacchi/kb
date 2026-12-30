import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// One question, everywhere the page shows it: the terminal's row and its answers, the number on the Terminals door,
// the chip in the header, the count in the tab's title. They show it together, and when it is answered they lose it together, wherever the answer
// was given. The terminals list of this spec never says that it was answered (it is behind, as it can be in life):
// the live row alone decides. All rows are synthetic. CHROMIUM only.

const ASKS = "t-e2e-lists";
const SID = "sid-e2e-lists";
const NAME = "Synthetic nightly build";
const SINCE = 1760000100;
const PROMPT = { lines: [" Do you want to proceed?", " \u276f 1. Yes", "   2. No"], token: "e2e lists" };
/** Longer than the time in which an answer that has just appeared takes no press. */
const SETTLED = 1_000;

interface Fake {
  /** What the session asks since; null for nothing. */
  since: number | null;
  keys: number;
}

const term = (id: string, o: Record<string, unknown> = {}) => ({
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
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  session_id: null,
  state: "working",
  blocked: false,
  ...o,
});

async function install(page: Page): Promise<Fake> {
  const fake: Fake = { since: SINCE, keys: 0 };
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    await route.fulfill({ response: res, json: { ...((await res.json()) as Record<string, unknown>), terminal_admitted: true } });
  });
  await page.route("**/api/terms", (route) =>
    route.request().method() === "GET" ? route.fulfill({ json: { terms: [term(TERM_ID), term(ASKS, { session_id: SID, blocked: true })] } }) : route.fallback(),
  );
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({
      json: {
        sessions: [
          {
            session_id: SID,
            harness: "claude",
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
            blocked: fake.since !== null,
            ...(fake.since === null ? {} : { blocked_since_unix: fake.since, request: { kind: "permission", tool: "Bash", summary: "cargo test" } }),
          },
        ],
      },
    }),
  );
  await page.route("**/api/terms/*/read", (route) => {
    const prompt = fake.since === null ? null : PROMPT;
    return route.fulfill({ json: { text: (prompt?.lines ?? ["Running"]).join("\n"), truncated: false, prompt } });
  });
  await page.route(/\/api\/dispatch\?/, (route) => route.fulfill({ status: 404, body: "" }));
  await page.route("**/api/terms/*/keys", (route) => {
    fake.keys += 1;
    return route.fulfill({ json: {} });
  });
  return fake;
}

const row = (page: Page) => page.locator(`[data-testid="hub-row"][data-term="${ASKS}"]`);

/** All that names the question, at this width. */
async function shows(page: Page, extra: string[], asked: boolean, timeout: number): Promise<void> {
  if (asked) await expect(row(page)).toHaveAttribute("data-run", "needs", { timeout });
  else await expect(row(page)).not.toHaveAttribute("data-run", "needs", { timeout });
  // The count in front of the title: what a tab in the background shows.
  await expect(page).toHaveTitle(asked ? /^\(1\) / : /^(?!\()/, { timeout });
  for (const id of ["term-answer", ...extra]) await expect(page.locator(`[data-testid="${id}"]`), id).toHaveCount(asked ? 1 : 0, { timeout });
}

for (const { what, viewport, extra, touch } of [
  { what: "computer", viewport: { width: 1280, height: 800 }, extra: ["door-badge-terminals"], touch: false },
  { what: "phone", viewport: { width: 390, height: 844 }, extra: ["tabbar-badge-terminals"], touch: true },
]) {
  test.describe(`one waiting state on a ${what}`, () => {
    test.use({ viewport, hasTouch: touch, isMobile: touch });

    test("answered here: every place loses the question at once, and none gets it back", async ({ page }) => {
      const fake = await install(page);
      await page.goto(`${BASE}/terminals`);
      await shows(page, extra, true, 20_000);
      const yes = page.getByRole("button", { name: `Allow once, ${NAME}` });
      await expect(yes).toHaveAttribute("aria-disabled", "false");
      await page.waitForTimeout(SETTLED);
      await (touch ? yes.tap() : yes.click());
      // The daemon still reports it: only the page knows.
      await shows(page, extra, false, 2_000);
      expect(fake.keys).toBe(1);
      fake.since = null;
      // Past the read that decides.
      await page.waitForTimeout(3_500);
      await shows(page, extra, false, 1_000);
    });

    test("answered elsewhere: every place loses it within the next look at the screen", async ({ page }) => {
      const fake = await install(page);
      await page.goto(`${BASE}/terminals`);
      await shows(page, extra, true, 20_000);
      fake.since = null;
      // Two seconds to the look, and the time to draw it; the poll of the rows alone would take ten.
      await shows(page, extra, false, 5_000);
      expect(fake.keys).toBe(0);
    });
  });
}
