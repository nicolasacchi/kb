import { test, expect, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// ASKBAR - the bar over an open terminal that says its agent waits for the person. Every press on it asks first
// whether the question still stands, and then goes to it: the keyboard to the terminal, or the turn of the
// Conversation that holds it. A question that was answered elsewhere leads nowhere: "Already answered", and the bar
// goes. The reads are routed and synthetic; Claude and omp, computer and phone. CHROMIUM only.

const SINCE = 1_760_000_000;
/** The live-status poll of the page (`POLL_MS` in web/src/hooks/useLiveSessions.ts). */
const LIVE_POLL_MS = 10_000;
const RULE = "\u2500".repeat(60);
/** What the terminal's screen holds while Claude asks, and once it was answered (the box one types in). */
const SCREEN = {
  asks: `${RULE}\n Do you want to proceed?\n \u276f 1. Yes\n   2. No`,
  box: `synthetic output\n${RULE}\n\u276f \n${RULE}`,
} as const;
const HARNESSES = ["claude", "omp"] as const;
type Harness = (typeof HARNESSES)[number];

interface World {
  harness: Harness;
  screen: keyof typeof SCREEN;
  /** What the live row says beside its fixed facts; null: the read fails (no connection). */
  row: Record<string, unknown> | null;
  screenReads: number;
}

const PERMISSION = { blocked: true, blocked_since_unix: SINCE, blocked_tool: "Bash", detail_reason: "Synthetic permission needed" };
const QUESTION = { blocked: true, blocked_since_unix: SINCE };

const at = (page: Page, id: string): Locator => page.getByTestId(id);
const keyboard = (page: Page): Locator => page.locator(".xterm-helper-textarea");
const answered = (page: Page): Locator => page.locator(".kb-toast", { hasText: "Already answered" });

const turn = (n: number, pending: boolean) => ({
  n,
  id: `t-0000000000${String(n).padStart(2, "0")}`,
  ts: null,
  prompt: `synthetic prompt ${n}`,
  answer: pending ? null : `synthetic answer ${n}`,
  asks: pending ? [{ kind: "ask", q: "Synthetic pending question?", options: ["alpha", "beta"], answer: null, pending: true }] : [],
  commits: [],
  files_touched: 0,
  errors: 0,
  subagents: { n: 0, errors: 0 },
});

/** The open terminal page. `drive` gives a phone its keys and composer. */
async function open(page: Page, harness: Harness, row: Record<string, unknown>, o: { phone?: boolean } = {}): Promise<World> {
  const world: World = { harness, screen: "asks", row, screenReads: 0 };
  await installFakeTerminal(page, { total: 300, seedLines: 100, harness, ...(o.phone ? { drive: true } : {}) });
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    await route.fulfill({ response: res, json: { ...((await res.json()) as object), terminal_admitted: true } });
  });
  await page.route("**/api/sessions/live-status", (route) =>
    world.row === null
      ? route.abort()
      : route.fulfill({
          json: {
            sessions: [
              {
                session_id: SID,
                harness: world.harness,
                holder: "agent",
                state: "working",
                source: "hook",
                confidence: "observed",
                since_unix: SINCE,
                since_secs: 10,
                resume: "",
                blocked: false,
                term: TERM_ID,
                ...world.row,
              },
            ],
          },
        }),
  );
  await page.route(`**/api/terms/${TERM_ID}/read`, (route) => {
    world.screenReads += 1;
    // As the daemon: a read that finds the input box closes the question.
    if (world.screen === "box" && world.row !== null) world.row = {};
    return route.fulfill({ json: { text: SCREEN[world.screen], truncated: false, prompt: null } });
  });
  // The last turn of the capture asks, and the capture is newer than the block.
  const rows = Array.from({ length: 24 }, (_, i) => turn(i + 1, i === 23));
  await page.route(`**/api/sessions/${SID}/view*`, (route) => {
    if (new URL(route.request().url()).searchParams.get("fields") !== "conversation") return route.fallback();
    return route.fulfill({
      json: {
        grammar: "session-view/1",
        session_id: SID,
        kb: "mem",
        artifact_id: "synthetic",
        turns_total: rows.length,
        conversation: { schema: "conversation/1", total: rows.length, from: 1, next_cursor: null, capture_gen: `${SINCE + 50}-24`, unchanged: false, rows },
      },
    });
  });
  await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
    route.fulfill({ json: { session_id: SID, kb: "mem", source_relative: "sessions/synthetic-asks.html" } }),
  );
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  await expect(at(page, "term-shell")).toHaveAttribute("data-kb-term-layout", o.phone ? "phone" : "desktop", { timeout: 20_000 });
  await expect(page.locator(o.phone ? "[data-kb-term-viewport]" : "[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  return world;
}

test.describe("ASKBAR the bar on a computer", () => {
  for (const harness of HARNESSES) {
    test(`${harness}: a permission has one button, and it gives the keyboard to the terminal`, async ({ page }) => {
      const world = await open(page, harness, PERMISSION);
      const bar = at(page, "needs-you");
      await expect(bar).toBeVisible({ timeout: 25_000 });
      await expect(bar.getByRole("button")).toHaveText(["Go to the question"]);
      await at(page, "term-tab-changes").click();
      await at(page, "needs-you-go").click();
      await expect(keyboard(page)).toBeFocused();
      // The panel beside the terminal stays as it was, and the question stands: the bar does too.
      await expect(at(page, "term-tab-changes")).toHaveAttribute("aria-selected", "true");
      await expect(bar).toBeVisible();
      await expect(answered(page)).toHaveCount(0);
      // Claude does not say that it was answered: its screen was asked before the press led anywhere.
      if (harness === "claude") expect(world.screenReads).toBeGreaterThan(0);
    });

    test(`${harness}: a captured question is shown in the Conversation; once answered the bar is gone`, async ({ page }) => {
      await page.clock.install();
      const world = await open(page, harness, QUESTION);
      const bar = at(page, "needs-you");
      await expect(bar).toHaveAttribute("data-source", "capture", { timeout: 25_000 });
      await expect(bar.getByRole("button")).toHaveText(["Show in Conversation", "Go to the question"]);
      await at(page, "term-tab-changes").click();
      await at(page, "needs-you-jump").click();
      await expect(at(page, "term-tab-conversation")).toHaveAttribute("aria-selected", "true");
      const asking = at(page, "conv-row").filter({ has: page.locator('[data-pending="true"]') });
      await expect(asking).toHaveCount(1);
      await expect(asking).toBeFocused();

      // Answered: the row says so, and nothing on the page asks any more, also not the turn that did.
      world.row = {};
      await page.clock.fastForward(LIVE_POLL_MS);
      await expect(bar).toHaveCount(0, { timeout: 25_000 });
      await expect(page.locator('[data-pending="true"]')).toHaveCount(0);
    });
  }

  // The report: an approval given in the terminal, with the bar still there and its buttons leading nowhere.
  for (const button of ["needs-you-go", "needs-you-jump"] as const) {
    test(`claude: ${button} on a question that was answered says so once, opens nothing and takes the bar away`, async ({ page }) => {
      const world = await open(page, "claude", QUESTION);
      await expect(at(page, "needs-you")).toHaveAttribute("data-source", "capture", { timeout: 25_000 });
      await at(page, "term-tab-changes").click();
      world.screen = "box";
      await at(page, button).click();
      await expect(answered(page)).toHaveCount(1);
      await expect(at(page, "needs-you")).toHaveCount(0);
      await expect(at(page, "term-tab-changes")).toHaveAttribute("aria-selected", "true");
      await expect(keyboard(page)).toBeFocused();
    });
  }

  test("kb is not sure: it says less, and only the terminal is offered", async ({ page }) => {
    await open(page, "omp", { ...QUESTION, asks_unsure: true, asks_more: 2 });
    const bar = at(page, "needs-you");
    await expect(bar).toHaveAttribute("data-doubt", "unsure", { timeout: 25_000 });
    await expect(at(page, "needs-you-line")).toContainText("May still be waiting for you");
    await expect(at(page, "needs-you-more")).toHaveText("and 2 more");
    await expect(bar.getByRole("button")).toHaveText(["Look at the terminal"]);
    await at(page, "needs-you-go").click();
    await expect(keyboard(page)).toBeFocused();
  });

  test("without a connection it says when the question came, and has no button", async ({ page }) => {
    await page.clock.install();
    const world = await open(page, "claude", PERMISSION);
    const bar = at(page, "needs-you");
    await expect(bar).toBeVisible({ timeout: 25_000 });
    world.row = null;
    await page.clock.fastForward(LIVE_POLL_MS);
    await expect(bar).toHaveAttribute("data-doubt", "offline", { timeout: 25_000 });
    await expect(at(page, "needs-you-line")).toHaveText(/^Not connected\. It asked at .*\d\d:\d\d\.$/);
    await expect(bar.getByRole("button")).toHaveCount(0);
    world.row = PERMISSION;
    await page.clock.fastForward(LIVE_POLL_MS);
    await expect(at(page, "needs-you-go")).toBeVisible({ timeout: 25_000 });
  });

  test("a request that the Dispatch board holds is answered there", async ({ page }) => {
    await page.route(/\/api\/dispatch\?/, (route) =>
      route.fulfill({
        json: {
          items: [
            {
              seq: 1,
              id: "d-1",
              at: SINCE,
              kind: "answer",
              actor: { label: "claimed", kind: "session", id: SID, harness: "claude", strength: "claimed" },
              to: { session_id: SID, harness: "claude", cwd_basename: "demo" },
              parent: null,
              depth: 0,
              root: "d-1",
              consent: "operator",
              state: "pending-operator",
              unconfirmed: false,
              text: "",
              answers: { tool: "Bash", args_sha: "ab", args_scrubbed: "synthetic command" },
            },
          ],
        },
      }),
    );
    await open(page, "claude", PERMISSION);
    await expect(at(page, "needs-you").getByRole("button")).toHaveText(["Answer on Dispatch"], { timeout: 25_000 });
    await at(page, "needs-you-dispatch").click();
    await expect(page).toHaveURL(/\/dispatch\?.*act=d-1/);
  });
});

test.describe("ASKBAR the bar on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

  for (const harness of HARNESSES) {
    test(`${harness}: one line with targets for a finger; Show opens the whole text`, async ({ page }) => {
      await open(page, harness, { ...PERMISSION, detail_reason: "Synthetic permission needed ".repeat(12), asks_more: 1 }, { phone: true });
      const bar = at(page, "needs-you");
      await expect(bar).toBeVisible({ timeout: 25_000 });
      await expect(at(page, "needs-you-more")).toHaveText("and 1 more");
      const m = await bar.evaluate((el) => {
        const probe = document.createElement("div");
        probe.style.cssText = "position:absolute;height:var(--touch-min)";
        el.append(probe);
        const finger = probe.getBoundingClientRect().height;
        probe.remove();
        const line = el.querySelector<HTMLElement>('[data-testid="needs-you-line"]')!;
        return {
          finger,
          bar: el.getBoundingClientRect().height,
          line: line.getBoundingClientRect().height,
          text: parseFloat(getComputedStyle(line).fontSize),
          room: document.documentElement.scrollWidth - window.innerWidth,
          buttons: [...el.querySelectorAll("button")].map((b) => {
            const r = b.getBoundingClientRect();
            return { w: r.width, h: r.height, right: r.right };
          }),
        };
      });
      expect(m.finger).toBeGreaterThanOrEqual(44);
      expect(m.buttons).toHaveLength(2);
      for (const b of m.buttons) {
        expect(b.w).toBeGreaterThanOrEqual(m.finger - 0.5);
        expect(b.h).toBeGreaterThanOrEqual(m.finger - 0.5);
        expect(b.right).toBeLessThanOrEqual(390);
      }
      expect(m.line, "the text is one line").toBeLessThan(2 * m.text);
      expect(m.bar, "the bar is one row").toBeLessThanOrEqual(m.finger + 12);
      expect(m.room, "nothing is wider than the screen").toBeLessThanOrEqual(0);

      await at(page, "needs-you-toggle").tap();
      await expect(at(page, "needs-you").locator('[data-testid="perm-says"]')).toContainText("wants to run a command");
      await expect(at(page, "needs-you").locator('[data-testid="perm-card"]')).toContainText("says: Synthetic permission needed");
      await expect(at(page, "needs-you-toggle")).toHaveText("Hide");
      await expect(at(page, "needs-you-jump")).toHaveCount(0);
    });
  }

  test("claude: Show on a question that was answered says so once and opens nothing", async ({ page }) => {
    const world = await open(page, "claude", PERMISSION, { phone: true });
    await expect(at(page, "needs-you")).toBeVisible({ timeout: 25_000 });
    world.screen = "box";
    await at(page, "needs-you-toggle").tap();
    await expect(answered(page)).toHaveCount(1);
    await expect(at(page, "needs-you")).toHaveCount(0);
    await expect(at(page, "needs-you-text")).toHaveCount(0);
  });
});
