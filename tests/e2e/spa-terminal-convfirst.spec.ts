import { test, expect, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { BOX, mockView } from "./fixtures/convview-phone";
import { MORE_SHEET, openMore } from "./fixtures/phone-more";
import { BAR_CONVERSATION, PHONE_CONV, PHONE_CONVERSATION, READER, READER_SCROLL, turnsSettled } from "./fixtures/reader";
import { pressTermMoreRow } from "./fixtures/term-more";

// "Open agents as: Conversation": a bound omp terminal opens as its conversation alone, over the whole pane.
// Until "Show terminal" the page asks for no ticket and opens no socket; it is read, answered and written to
// without them. The `/view` read, the ticket, the stream and the Drive routes are fakes with SYNTHETIC content;
// the page, the view, the composer and the terminal are real.

interface Stats {
  tickets: number;
  sockets: number;
  drive: Array<{ op: string; json: Record<string, unknown> | null }>;
  prompt: { lines: string[]; token: string };
  setBlocked(on: boolean, tool?: string, request?: unknown): void;
  listRow(patch: Record<string, unknown>): void;
}

/** The answers take a press only after they have stood still for 700 ms. */
const SETTLED = 800;
const INPUT = '[data-testid="kb-drive-input"]';
const SHOW = '[data-testid="convpanel-show-terminal"]';
const DESKTOP_LIVE = '[data-kb-term][data-kb-term-phase="live"]';
const PHONE_LIVE = '[data-kb-term-viewport][data-kb-term-phase="live"]';

async function open(page: Page, o: { as?: "conversation"; session?: boolean; phone?: boolean } = {}): Promise<Stats> {
  if (o.phone) await installCloseWatcherStub(page);
  const stats = (await installFakeTerminal(page, {
    total: 300,
    seedLines: 300,
    harness: "omp",
    tailText: BOX,
    drive: true,
    bracketPaste: true,
    viewer: "ws-e2eviewer01",
  })) as unknown as Stats;
  if (o.session === false) stats.listRow({ harness: "shell", session_id: null, state: null });
  await mockView(page, 24);
  if (o.as) await page.addInitScript((v) => window.localStorage.setItem("kb.term.openAs", v), o.as);
  await page.goto(`${BASE}/term/${TERM_ID}`);
  return stats;
}

const ops = (stats: Stats, op: string): Array<Record<string, unknown> | null> => stats.drive.filter((d) => d.op === op).map((d) => d.json);

/** The conversation is there and nothing of a terminal is. */
async function alone(page: Page, stats: Stats): Promise<void> {
  await expect(page.locator(READER)).toBeVisible({ timeout: 30_000 });
  await expect(page.locator(READER)).toContainText("synthetic answer 23");
  await expect(page.locator(".xterm")).toHaveCount(0);
  expect(stats.tickets).toBe(0);
  expect(stats.sockets).toBe(0);
}

interface Place {
  id: string;
  offset: number;
}
/** The turn at the list's top edge, or turn `id`, and where it stands under that edge. */
const place = (page: Page, id: string | null): Promise<Place | null> =>
  page.locator(READER_SCROLL).evaluate((el, want) => {
    const top = el.getBoundingClientRect().top;
    for (const t of Array.from(el.querySelectorAll<HTMLElement>("[data-turn]"))) {
      const r = t.getBoundingClientRect();
      if (want === null ? r.bottom > top : t.dataset.turn === want) return { id: t.dataset.turn ?? "", offset: r.top - top };
    }
    return null;
  }, id);

/** Scroll the conversation to its middle and say what is read there. */
async function readInTheMiddle(page: Page): Promise<Place> {
  await turnsSettled(page);
  await page.locator(READER_SCROLL).evaluate((e) => {
    e.scrollTop = Math.round((e.scrollHeight - e.clientHeight) / 2);
  });
  await page.waitForTimeout(400);
  await turnsSettled(page);
  return (await place(page, null))!;
}

async function backAt(page: Page, was: Place): Promise<void> {
  await expect.poll(async () => Math.abs(((await place(page, was.id))?.offset ?? Number.NaN) - was.offset), { message: `the place of ${was.id}` }).toBeLessThanOrEqual(4);
}

test.describe("conversation first, desktop", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("opens with no ticket and no socket, over the whole pane, and is written to there", async ({ page }) => {
    const stats = await open(page, { as: "conversation" });
    await alone(page, stats);
    const m = await page.evaluate(() => {
      const box = (s: string) => document.querySelector(s)!.getBoundingClientRect();
      const [pane, bar, view, dock] = ['[data-kb-alone="desktop"]', ".kb-term__bar", "[data-kb-convview]", ".kb-convpanel__dock"].map(box);
      return { underBar: view.top - bar.bottom, toDock: dock.top - view.bottom, below: pane.bottom - dock.bottom, narrower: pane.width - view.width };
    });
    // Nothing between them but the pane's own padding and border.
    for (const [what, px] of Object.entries(m)) expect(Math.abs(Number(px)), what).toBeLessThanOrEqual(24);

    await page.locator(INPUT).click();
    await page.keyboard.type("line one");
    await page.keyboard.press("Shift+Enter");
    await page.keyboard.type("line two");
    await page.keyboard.press("Enter");
    await expect.poll(() => ops(stats, "paste")).toEqual([{ text: "line one\nline two", enter: true }]);
    await expect(page.locator(INPUT)).toHaveValue("");
    await expect(page.locator(INPUT)).toBeFocused();
    await alone(page, stats);
  });

  test("a question is answered without a terminal, bound to the prompt that was read", async ({ page }) => {
    const stats = await open(page, { as: "conversation" });
    await alone(page, stats);
    stats.setBlocked(true, "Bash", { kind: "permission", tool: "Bash", summary: "cargo test" });
    // omp takes no digits: Enter is the answer, on the option its cursor is on; a plain yes is Allow once, as everywhere.
    const yes = page.locator('[data-testid="convpanel-ask"] [data-testid="answer-Enter"]');
    // The live status is polled every 10 s.
    await expect(yes).toBeVisible({ timeout: 20_000 });
    await expect(yes).toHaveText("Allow once");
    await expect(page.locator('[data-testid="answer-screen"]')).toContainText("Do you want to proceed?");
    await expect(yes).toHaveAttribute("aria-disabled", "false");
    await page.waitForTimeout(SETTLED);
    await yes.click();
    await expect.poll(() => ops(stats, "keys")).toEqual([{ keys: ["Enter"], prompt: stats.prompt.token }]);
    expect(stats.tickets).toBe(0);
    expect(stats.sockets).toBe(0);
  });

  test("Show terminal connects once; back and forth keeps the draft, the place and the connection", async ({ page }) => {
    const stats = await open(page, { as: "conversation" });
    await alone(page, stats);
    await page.locator(INPUT).fill("half a thought");
    const was = await readInTheMiddle(page);

    await page.locator(SHOW).click();
    await expect(page.locator(DESKTOP_LIVE)).toBeVisible({ timeout: 30_000 });
    await expect(page.locator(READER)).toHaveCount(0);
    expect(stats.tickets).toBe(1);
    expect(stats.sockets).toBe(1);

    await page.locator(BAR_CONVERSATION).click();
    await expect(page.locator(READER)).toBeVisible();
    // The terminal is kept, out of the page's sight.
    await expect(page.locator(".xterm:visible")).toHaveCount(0);
    await expect(page.locator(INPUT)).toHaveValue("half a thought");
    await backAt(page, was);

    // The same icon, the other way, to the terminal that was kept.
    await page.locator(BAR_CONVERSATION).click();
    await expect(page.locator(DESKTOP_LIVE)).toBeVisible();
    expect(stats.tickets).toBe(1);
    expect(stats.sockets).toBe(1);
  });

  test("a command that may open a menu opens the terminal with it, not entered, and says so", async ({ page }) => {
    const stats = await open(page, { as: "conversation" });
    await alone(page, stats);
    await page.locator(INPUT).fill("/model");
    await page.locator(INPUT).press("Enter");
    await expect(page.getByText("/model may open a menu")).toBeVisible();
    await expect(page.locator(DESKTOP_LIVE)).toBeVisible({ timeout: 30_000 });
    expect(ops(stats, "paste")).toEqual([{ text: "/model" }]);
    expect(ops(stats, "keys")).toEqual([]);
  });

  test("a shell opens its terminal, whatever is set", async ({ page }) => {
    const stats = await open(page, { as: "conversation", session: false });
    await expect(page.locator(DESKTOP_LIVE)).toBeVisible({ timeout: 30_000 });
    await expect(page.locator(READER)).toHaveCount(0);
    expect(stats.tickets).toBe(1);
  });

  test("the default opens the terminal; the More menu changes that for the next time", async ({ page }) => {
    const stats = await open(page);
    await expect(page.locator(DESKTOP_LIVE)).toBeVisible({ timeout: 30_000 });
    await expect(page.locator(READER)).toHaveCount(0);

    // One terminal the other way, and back to it: the connection is the same one.
    await pressTermMoreRow(page, "kb-term-conversation-only");
    await expect(page.locator('[data-kb-alone="desktop"]')).toBeVisible();
    await page.locator(BAR_CONVERSATION).click();
    await expect(page.locator(DESKTOP_LIVE)).toBeVisible();
    expect(stats.sockets).toBe(1);

    await pressTermMoreRow(page, "kb-term-open-as");
    // The view on the page stays what it is.
    await expect(page.locator(DESKTOP_LIVE)).toBeVisible();
    const before = { tickets: stats.tickets, sockets: stats.sockets };
    await page.reload();
    await expect(page.locator(READER)).toBeVisible({ timeout: 30_000 });
    expect({ tickets: stats.tickets, sockets: stats.sockets }).toEqual(before);
    await expect(page.locator(".xterm")).toHaveCount(0);
  });
});

test.describe("conversation first, phone 390x844", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("opens with no ticket and no socket; the message goes from the same composer", async ({ page }) => {
    const stats = await open(page, { as: "conversation", phone: true });
    await alone(page, stats);
    const m = await page.evaluate(() => {
      const box = (s: string) => document.querySelector(s)!.getBoundingClientRect();
      const conv = box(".kb-term-phone__conv");
      const dock = box(".kb-convpanel__dock");
      const small = [...document.querySelectorAll<HTMLElement>(".kb-convpanel__btn")].filter((b) => b.getBoundingClientRect().height < 44).map((b) => b.dataset.testid);
      return { toDock: dock.top - conv.bottom, width: conv.width, bottom: dock.bottom, small, sideways: document.documentElement.scrollWidth };
    });
    expect(Math.abs(m.toDock)).toBeLessThanOrEqual(16);
    expect(m.width).toBe(390);
    expect(m.bottom).toBeLessThanOrEqual(844);
    expect(m.small).toEqual([]);
    expect(m.sideways).toBeLessThanOrEqual(390);

    await page.locator(INPUT).fill("go on");
    await page.locator('[data-testid="kb-drive-send"]').click();
    await expect.poll(() => ops(stats, "paste")).toEqual([{ text: "go on", enter: true }]);
    await alone(page, stats);
  });

  test("Show terminal of the More sheet connects once; the title bar's icon goes back to the draft and the place", async ({ page }) => {
    const stats = await open(page, { as: "conversation", phone: true });
    await alone(page, stats);
    await page.locator(INPUT).fill("half a thought");
    const was = await readInTheMiddle(page);

    await openMore(page);
    await page.locator(`${MORE_SHEET} [data-testid="kb-term-more-item-show-terminal"]`).click();
    await expect(page.locator(PHONE_LIVE)).toBeVisible({ timeout: 30_000 });
    await expect(page.locator(PHONE_CONV)).toHaveCount(0);
    expect(stats.tickets).toBe(1);
    expect(stats.sockets).toBe(1);

    await page.locator(PHONE_CONVERSATION).click();
    await expect(page.locator('[data-kb-alone="phone"]')).toBeVisible();
    await expect(page.locator(INPUT)).toHaveValue("half a thought");
    await backAt(page, was);
    expect(stats.tickets).toBe(1);
    expect(stats.sockets).toBe(1);
  });
});
