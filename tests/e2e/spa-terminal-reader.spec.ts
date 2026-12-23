import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";
import { BOX, announceCapture, beatSession, mockLiveView, type LiveView } from "./fixtures/conv-view-mock";
import {
  BAR_CONVERSATION,
  PANEL,
  READER,
  READER_BAR,
  READER_CLOSE,
  READER_FONT_KEY,
  READER_FULL_KEY,
  READER_SCROLL,
  closeReader,
  openReader,
  readerMode,
  recordGridCalls,
  seedReaderMode,
  termScroll,
  turnsSettled,
  typedInto,
  wheelOverTerm,
  type ReaderMode,
} from "./fixtures/reader";

// READER - the reader window on the desktop: the session as a conversation, over the whole browser
// window, with the agent's prompt live under it. The rules, one test each:
//   open    only by the reader's own act (the title bar's icon); every scroll of the terminal is the
//           terminal's own scroll-back;
//   close   only by its Close button, the icon again, and Esc while the keyboard is inside it;
//   prompt  the strip under it shows the prompt box whole and takes the typing the whole time;
//   full    the window is covered by CSS alone: no Fullscreen API, no grid request, the xterm keeps
//           its grid; one button switches to "in the pane" and the choice is remembered;
//   scroll  the wheel and the Shift keys scroll the reader, nothing chains to the page;
//   copy    a selection survives a new turn and copies; one button copies the conversation;
//   size    its own text size, 10 to 28, absent = the terminal's;
//   back    switched away from with the reader open, a terminal opens it again on the way back.
// The `/view` read is mocked with SYNTHETIC turns; the xterm, the panel and the fake tap's recorded
// input are real. CHROMIUM desktop only.

interface Stats {
  inputs: string[];
}

const HOST = "[data-kb-term]";
const TEXTAREA = ".xterm-helper-textarea";
const TURN = '[data-testid="convview-turn"]';
const FIND_INPUT = '[data-testid="convview-find-input"]';
const FULL = '[data-testid="convview-full"]';
const FONT_DOWN = '[data-testid="convview-font-down"]';
const FONT_SIZE = '[data-testid="convview-font-size"]';
const FONT_UP = '[data-testid="convview-font-up"]';
const COPY_ALL = '[data-testid="convview-copy-all"]';
/** The synthetic prompt box (BOX): rule, typed line, rule, two status rows. */
const BOX_ROWS = 5;
/** The title the synthetic program sets for its terminal (OSC 0): the name the title bar and the reader's bar show. */
const NAME = "Synthetic reader task";
const SET_TITLE = `\u001b]0;${NAME}\u0007`;

interface Opened {
  stats: Stats;
  view: LiveView;
  /** Every grid request the page sent (`take-size`, `release-size`, `resize`). */
  grid: string[];
}

/**
 * Open the fake terminal with a conversation of `turns` SYNTHETIC turns behind it. The grid is held by a
 * local attach, so the one fit a panel sends for its window when it opens is out of the picture: any
 * grid request seen here was caused by the reader.
 */
async function open(page: Page, o: { turns?: number; mode?: ReaderMode; shell?: boolean; working?: boolean } = {}): Promise<Opened> {
  if (o.mode) await seedReaderMode(page, o.mode);
  const grid = recordGridCalls(page);
  // `working`: the fake answers the live-status read itself (a session that is working), so the run state
  // on show does not depend on what other tests told the daemon about this synthetic session.
  const stats = (await installFakeTerminal(page, {
    total: 300,
    seedLines: 300,
    harness: "claude",
    tailText: SET_TITLE + BOX,
    gridOwner: "local:1",
    ...(o.working ? { drive: true } : {}),
  })) as Stats;
  const view = await mockLiveView(page, o.turns ?? 40);
  await page.goto(`${BASE}/${o.shell ? "terminals" : "term"}/${TERM_ID}`);
  await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await awaitFitSettled(page);
  return { stats, view, grid };
}

const termGrid = (page: Page): Promise<{ cols: number; rows: number }> =>
  page.evaluate(() => {
    const t = (document.querySelector("[data-kb-term]") as unknown as { __kbTerm: { cols: number; rows: number } }).__kbTerm;
    return { cols: t.cols, rows: t.rows };
  });

const listTop = (page: Page): Promise<number> => page.locator(READER_SCROLL).evaluate((e) => e.scrollTop);
/**
 * How far the list stands from its end. Older turns load above it while it is scrolled toward them: that
 * moves `scrollTop` and not the text, so a move up is read as this distance growing.
 */
const fromEnd = (page: Page): Promise<number> => page.locator(READER_SCROLL).evaluate((e) => Math.round(e.scrollHeight - e.clientHeight - e.scrollTop));
const atEnd = async (page: Page): Promise<boolean> => (await fromEnd(page)) <= 2;
/** The turns the default conversation of `open` has: with all of them in the list nothing older is left to load. */
const TURNS = 40;
const loaded = turnsSettled;
/** The first turn in the list as it is loaded now. */
const firstTurn = (page: Page): Promise<string> => page.locator(TURN).first().evaluate((e) => (e as HTMLElement).dataset.turn ?? "");
/**
 * Is the list at its start as the reader sees it: `first`, the turn that was first when the key was pressed,
 * stands at the list's top edge (older turns may have loaded above it since, keeping it there), or the list
 * is at its very top.
 */
async function atStart(page: Page, first: string): Promise<boolean> {
  if ((await listTop(page)) === 0) return true;
  const at = await readingPlace(page, first);
  return at !== null && at.offset >= -2 && at.offset <= 80;
}
/** Go up, by `step`, until every turn is in the list and the list stands at its very top. */
async function toVeryTop(page: Page, step: () => Promise<void>): Promise<void> {
  for (let i = 0; i < 12; i += 1) {
    await step();
    if ((await loaded(page)) === TURNS && (await listTop(page)) === 0) return;
  }
  throw new Error(`the list did not reach its very top: ${await loaded(page)} of ${TURNS} turns, scrollTop ${await listTop(page)}`);
}
const pageTop = (page: Page): Promise<number> => page.evaluate(() => (document.scrollingElement as HTMLElement).scrollTop);
const stored = (page: Page, key: string): Promise<string | null> => page.evaluate((k) => window.localStorage.getItem(k), key);

async function wheelAt(page: Page, sel: string, deltaY: number, rep: number): Promise<void> {
  const b = (await page.locator(sel).boundingBox())!;
  await page.mouse.move(b.x + b.width / 2, b.y + Math.min(b.height / 2, 60));
  for (let i = 0; i < rep; i += 1) {
    await page.mouse.wheel(0, deltaY);
    await page.waitForTimeout(40);
  }
}

/** Where a turn stands: `top` in the window, `offset` under the list's top edge (the list's own box may move). */
interface Place {
  id: string;
  top: number;
  offset: number;
}

/** The reading place: the first turn that starts inside the list. With `id`, where THAT turn stands now (null: not in the list). */
const readingPlace = (page: Page, id?: string): Promise<Place | null> =>
  page.evaluate(
    (sel) => {
      const list = document.querySelector(sel.scroll)!.getBoundingClientRect();
      for (const t of document.querySelectorAll<HTMLElement>(sel.turn)) {
        const r = t.getBoundingClientRect();
        if (sel.id === null ? r.top >= list.top - 0.5 : t.dataset.turn === sel.id) return { id: t.dataset.turn ?? "", top: Math.round(r.top), offset: Math.round(r.top - list.top) };
      }
      return null;
    },
    { scroll: READER_SCROLL, turn: TURN, id: id ?? null },
  );
/** The reader's text grows and shrinks around the turn being read: its top stays within this many px of where it was. */
const PLACE_SLACK_PX = 24;

test.describe("READER desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  test("open: Shift+PageUp, a long wheel and a drag of the scrollbar scroll the terminal's own history and open nothing; the icon opens it over the whole window", async ({ page }) => {
    await open(page);
    const start = await termScroll(page);
    expect(start.y).toBe(start.base);

    await page.locator(TEXTAREA).focus();
    await page.keyboard.press("Shift+PageUp");
    await expect.poll(async () => (await termScroll(page)).y).toBeLessThan(start.base);
    const afterKey = (await termScroll(page)).y;

    await wheelOverTerm(page, -300, 4);
    await expect.poll(async () => (await termScroll(page)).y).toBeLessThan(afterKey);
    const afterWheel = (await termScroll(page)).y;

    // xterm's own scrollbar: hover shows it, a drag of its slider to the top goes on through the history.
    const slider = page.locator(`${HOST} .xterm-scrollable-element > .scrollbar.vertical .slider`);
    const track = (await page.locator(`${HOST} .xterm-scrollable-element > .scrollbar.vertical`).boundingBox())!;
    await page.mouse.move(track.x + track.width / 2, track.y + track.height / 2);
    const s = (await slider.boundingBox())!;
    await page.mouse.move(s.x + s.width / 2, s.y + s.height / 2);
    await page.mouse.down();
    await page.mouse.move(s.x + s.width / 2, track.y + 2, { steps: 8 });
    await page.mouse.up();
    await expect.poll(async () => (await termScroll(page)).y).toBeLessThan(afterWheel);

    await page.waitForTimeout(800);
    await expect(page.locator(READER)).toHaveCount(0);
    expect(await readerMode(page)).toBeNull();

    await openReader(page);
    expect(await readerMode(page)).toBe("full");
    await expect(page.locator(READER)).toHaveAttribute("data-full", /.*/);
    await expect(page.locator(READER)).toHaveAttribute("data-testid", "convview");
    // Opening pins the live terminal at its end: the prompt is what shows under the reader.
    await expect.poll(async () => {
      const t = await termScroll(page);
      return t.y === t.base;
    }).toBe(true);
  });

  test("close: no wheel anywhere, no Enter, no Esc typed in the terminal and no Find closes it; they reach where they belong", async ({ page }) => {
    const { stats } = await open(page);
    await openReader(page);

    // Past both ends, over the list and over the live strip: the list stops, the page does not move, it stays.
    // (Older turns load above as the top comes near: wheel until the very first one is at the top.)
    await toVeryTop(page, () => wheelAt(page, READER_SCROLL, -600, 12));
    await wheelAt(page, READER_SCROLL, -600, 4);
    expect(await listTop(page)).toBe(0);
    await wheelAt(page, READER_SCROLL, 600, 16);
    await expect.poll(() => atEnd(page)).toBe(true);
    await wheelAt(page, READER_SCROLL, 600, 4);
    await wheelAt(page, `${HOST} .xterm-screen`, 600, 4);
    await wheelAt(page, `${HOST} .xterm-screen`, -600, 4);
    await page.waitForTimeout(300);
    await expect(page.locator(READER)).toBeVisible();
    expect(await pageTop(page)).toBe(0);
    const t = await termScroll(page);
    expect(t.y, "the terminal under the reader stays at its end").toBe(t.base);

    // The keyboard is the terminal's: Enter and Esc are the agent's.
    await page.locator(TEXTAREA).focus();
    await page.keyboard.type("a");
    await page.keyboard.press("Enter");
    await page.keyboard.press("Escape");
    await expect.poll(() => typedInto(stats)).toContain("a\r\u001b");
    await page.waitForTimeout(300);
    await expect(page.locator(READER)).toBeVisible();

    // Find is the reader's own; its Esc is its own too.
    await page.locator(FIND_INPUT).click();
    await page.locator(FIND_INPUT).fill("prompt");
    await page.keyboard.press("Escape");
    await expect(page.locator(FIND_INPUT)).toHaveValue("");
    await page.waitForTimeout(300);
    await expect(page.locator(READER)).toBeVisible();
  });

  test("close: Esc with the keyboard inside the reader closes it, after an open find took its own Esc; the keyboard is the terminal's again", async ({ page }) => {
    const { stats } = await open(page);
    await openReader(page);
    await page.locator(FIND_INPUT).click();
    await page.locator(FIND_INPUT).fill("prompt");
    await page.keyboard.press("Escape");
    await expect(page.locator(FIND_INPUT)).toHaveValue("");
    await expect(page.locator(READER)).toBeVisible();
    // Find let the keyboard go to the reader's list: it is still inside the reader, so the next Esc is the reader's.
    await expect(page.locator(READER_SCROLL)).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page.locator(READER)).toHaveCount(0);
    expect(await readerMode(page)).toBeNull();
    expect(typedInto(stats), "that Esc was the reader's, the agent did not get it").not.toContain("\u001b");
    await page.keyboard.type("z");
    await expect.poll(() => typedInto(stats)).toContain("z");
  });

  for (const mode of ["full", "pane"] as const) {
    test(`prompt: the strip under the reader shows the prompt box whole and takes the typing, ${mode === "full" ? "full screen" : "in the pane"}`, async ({ page }) => {
      const { stats } = await open(page, { mode });
      await openReader(page);
      expect(await readerMode(page)).toBe(mode);
      const g = await page.evaluate(
        (sel) => {
          const t = (document.querySelector("[data-kb-term]") as unknown as { __kbTerm: { rows: number } }).__kbTerm;
          const view = document.querySelector(sel)!.getBoundingClientRect();
          const screen = document.querySelector("[data-kb-term] .xterm-screen")!.getBoundingClientRect();
          return { viewBottom: view.bottom, screenBottom: screen.bottom, cell: screen.height / t.rows, inner: window.innerHeight };
        },
        READER,
      );
      const note = JSON.stringify(g);
      // The five rows of the prompt box are under the reader and inside the window.
      expect(g.viewBottom, note).toBeLessThanOrEqual(g.screenBottom - BOX_ROWS * g.cell + 2);
      expect(g.screenBottom, note).toBeLessThanOrEqual(g.inner + 1);
      await page.locator(TEXTAREA).focus();
      await page.keyboard.type("hello prompt");
      await expect.poll(() => typedInto(stats)).toContain("hello prompt");
      await expect(page.locator(READER)).toBeVisible();
    });
  }

  test("full: the window is covered by CSS, not the Fullscreen API; the reader's bar names the terminal and its state; the xterm keeps its grid; no grid request; the mode button is remembered", async ({ page }) => {
    const { grid } = await open(page, { working: true });
    const before = await termGrid(page);
    await expect(page.locator('[data-testid="kb-term-name"]')).toHaveText(NAME, { timeout: 15_000 });
    await expect(page.locator('[data-testid="kb-term-state"]')).toHaveText("working", { timeout: 25_000 });

    await openReader(page);
    expect(await readerMode(page)).toBe("full");
    const box = (await page.locator(PANEL).boundingBox())!;
    expect({ x: Math.round(box.x), y: Math.round(box.y), w: Math.round(box.width), h: Math.round(box.height) }).toEqual({ x: 0, y: 0, w: 1280, h: 720 });
    expect(await page.evaluate(() => document.fullscreenElement === null)).toBe(true);
    // The panel's own title bar is out of the way; what it said is in the reader's bar.
    await expect(page.locator(BAR_CONVERSATION)).toBeHidden();
    await expect(page.locator(READER_BAR)).toContainText(NAME);
    await expect(page.locator(READER_BAR)).toContainText("working");
    expect(await termGrid(page), "the grid is not what moved").toEqual(before);

    // In the pane: today's geometry, the title bar back, the icon pressed.
    await page.locator(FULL).click();
    await expect.poll(() => readerMode(page)).toBe("pane");
    await expect(page.locator(BAR_CONVERSATION)).toBeVisible();
    await expect(page.locator(BAR_CONVERSATION)).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(READER)).not.toHaveAttribute("data-full", /.*/);
    expect(await stored(page, READER_FULL_KEY)).toBe("0");
    expect(await termGrid(page)).toEqual(before);

    // The choice outlives the page.
    await page.reload();
    await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await awaitFitSettled(page);
    await openReader(page);
    expect(await readerMode(page)).toBe("pane");
    await page.locator(FULL).click();
    await expect.poll(() => readerMode(page)).toBe("full");
    expect(await stored(page, READER_FULL_KEY)).toBe("1");

    await closeReader(page);
    await awaitFitSettled(page);
    await page.waitForTimeout(600);
    expect(await termGrid(page)).toEqual(before);
    expect(grid, "opening, switching mode and closing the reader ask for no grid").toEqual([]);
  });

  test("scroll: Shift+PageUp, PageDown, Home and End typed in the terminal scroll the reader; the terminal stays at its end; Latest goes to the end", async ({ page }) => {
    const { stats } = await open(page);
    await openReader(page);
    await expect.poll(() => page.locator(READER_SCROLL).evaluate((e) => e.scrollHeight > e.clientHeight)).toBe(true);
    await expect.poll(() => atEnd(page)).toBe(true);

    await page.locator(TEXTAREA).focus();
    await page.keyboard.press("Shift+PageUp");
    await expect.poll(() => fromEnd(page)).toBeGreaterThan(100);
    await loaded(page);
    const up = await fromEnd(page);
    await page.keyboard.press("Shift+PageUp");
    await expect.poll(() => fromEnd(page)).toBeGreaterThan(up + 100);
    const upper = await fromEnd(page);
    await page.keyboard.press("Shift+PageDown");
    await expect.poll(() => fromEnd(page)).toBeLessThan(upper - 100);
    // Home goes to the start of what is loaded: its first turn is at the top edge, and stays there while
    // the older turns load above it.
    const first = await firstTurn(page);
    await page.keyboard.press("Shift+Home");
    await expect.poll(() => atStart(page, first)).toBe(true);
    // Home again until nothing older is left: then the start is the very top.
    await toVeryTop(page, () => page.keyboard.press("Shift+Home"));
    // At the top nothing more happens, and nothing reaches the page.
    await page.keyboard.press("Shift+PageUp");
    await page.waitForTimeout(200);
    expect(await listTop(page)).toBe(0);
    expect(await pageTop(page)).toBe(0);
    const t = await termScroll(page);
    expect(t.y, "the keys scrolled the reader, not the terminal").toBe(t.base);
    expect(typedInto(stats), "and were not typed to the agent").toBe("");

    // Every turn is in the list now, so Home is the very top with no load behind it.
    await page.locator('[data-testid="convview-latest"]').click();
    await expect.poll(() => atEnd(page)).toBe(true);
    expect(await loaded(page)).toBe(TURNS);
    await page.keyboard.press("Shift+Home");
    await expect.poll(() => listTop(page)).toBe(0);
    await page.keyboard.press("Shift+End");
    await expect.poll(() => atEnd(page)).toBe(true);
    await expect(page.locator(READER)).toBeVisible();
  });

  test("copy: a mouse selection survives a new turn and the text under it does not move; Ctrl+C copies it and is not sent to the agent; a typed character goes to the prompt", async ({ page, context, request }) => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    const { stats, view } = await open(page, { turns: 24 });
    await beatSession(request, "start");
    await openReader(page);
    await expect(page.locator(READER)).toContainText("synthetic answer 23");
    // Scrolled up, with a selection drawn by the mouse across one line of an answer.
    await page.locator(READER_SCROLL).evaluate((e) => {
      e.scrollTop = Math.max(0, e.scrollTop - 300);
    });
    await loaded(page);
    const line = await page.evaluate(
      (sel) => {
        const list = document.querySelector(sel.scroll)!.getBoundingClientRect();
        for (const t of document.querySelectorAll<HTMLElement>(sel.turn)) {
          const r = t.getBoundingClientRect();
          if (!(t.textContent ?? "").includes("synthetic answer") || r.top < list.top + 8 || r.top > list.bottom - 60) continue;
          const walker = document.createTreeWalker(t, NodeFilter.SHOW_TEXT);
          for (let n = walker.nextNode(); n; n = walker.nextNode()) {
            if (!(n.textContent ?? "").includes("filler text")) continue;
            const range = document.createRange();
            range.selectNodeContents(n);
            const b = range.getClientRects()[0];
            return { x: b.left + 4, y: b.top + b.height / 2, right: Math.min(b.right - 4, b.left + 320) };
          }
        }
        return null;
      },
      { scroll: READER_SCROLL, turn: TURN },
    );
    expect(line, "an answer line is on screen to select").not.toBeNull();
    await page.mouse.move(line!.x, line!.y);
    await page.mouse.down();
    await page.mouse.move(line!.right, line!.y, { steps: 6 });
    await page.mouse.up();
    const selected = await page.evaluate(() => window.getSelection()!.toString());
    expect(selected.length).toBeGreaterThan(5);
    const place = (await readingPlace(page))!;
    expect(place).not.toBeNull();

    // Two more turns are captured: the reader reads the conversation again and loads them.
    const readsBefore = view.reads.length;
    view.grow(2);
    await announceCapture(request);
    await expect
      .poll(() => view.reads.slice(readsBefore).some((q) => (new URLSearchParams(q).get("fields") ?? "").split(",").includes("turns")), { timeout: 30_000 })
      .toBe(true);
    await page.waitForTimeout(600);
    expect(await page.evaluate(() => window.getSelection()!.toString()), "the selection is still held").toBe(selected);
    // In the window, not against the list's own top edge: the "Answer in progress" line above the list goes with the turn.
    const now = await readingPlace(page, place.id);
    expect(Math.abs((now?.top ?? Number.NaN) - place.top), `the text moved under the reader: ${JSON.stringify({ place, now })}`).toBeLessThanOrEqual(2);

    await page.keyboard.press("Control+c");
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe(selected);
    expect(typedInto(stats), "Ctrl+C was a copy, not an interrupt").not.toContain("\u0003");

    // With the selection still held, a printable character is for the prompt and is not lost.
    await page.keyboard.type("q");
    await expect.poll(() => typedInto(stats)).toContain("q");
    await expect(page.locator(READER)).toBeVisible();
    await beatSession(request, "end");
  });

  test("copy: Copy conversation puts every loaded turn on the clipboard as Markdown, says how many, and says so when older ones are not loaded", async ({ page, context }) => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await open(page, { turns: 24 });
    await openReader(page);
    await expect(page.locator(READER)).toContainText("synthetic answer 23");
    const clip = (): Promise<string> => page.evaluate(() => navigator.clipboard.readText());
    const heads = (text: string): number => (text.match(/^\*\*(You|Claude)\*\*/gm) ?? []).length;

    // It opens on the newest turns: those are what is copied, and the toast says the older ones are not in it.
    const first = await loaded(page);
    expect(first).toBeLessThan(24);
    await page.locator(COPY_ALL).click();
    await expect(page.getByText(`Copied ${first} turns. Older turns are not loaded, so they are not in it.`)).toBeVisible();
    const part = await clip();
    expect(heads(part)).toBe(first);
    expect(part).toContain("synthetic answer 23.");
    expect(part).not.toContain("synthetic operator prompt number 0\n");

    // Read to the top, everything is loaded: all 24, who first and then the text, in the order it was said.
    await page.locator(TEXTAREA).focus();
    for (let i = 0; i < 6 && (await loaded(page)) < 24; i += 1) await page.keyboard.press("Shift+Home");
    expect(await loaded(page)).toBe(24);
    await page.locator(COPY_ALL).click();
    await expect(page.getByText("Copied 24 turns", { exact: true })).toBeVisible();
    const all = await clip();
    expect(heads(all)).toBe(24);
    expect(all.startsWith("**You**")).toBe(true);
    for (const n of [0, 1, 22, 23]) expect(all).toContain(n % 2 === 0 ? `synthetic operator prompt number ${n}` : `synthetic answer ${n}.`);
    expect(all.indexOf("synthetic operator prompt number 0"), "in the order it was said").toBeLessThan(all.indexOf("synthetic answer 23."));
  });

  test("size: Smaller and Larger move the reader's own text size between 10 and 28 and store it; the size button goes back to the terminal's; the reading place holds; nothing is asked of the grid", async ({ page }) => {
    const { grid } = await open(page);
    await openReader(page);
    const px = (): Promise<number> => page.locator(TURN).first().evaluate((e) => Number.parseFloat(getComputedStyle(e).fontSize));
    // Absent: the terminal's size (14 by default).
    expect(await stored(page, READER_FONT_KEY)).toBeNull();
    await expect(page.locator(FONT_SIZE)).toContainText("14");
    const base = await px();

    // Away from the end (at its end the list stays at its end, whatever the size).
    await loaded(page);
    await page.locator(READER_SCROLL).evaluate((e) => {
      e.scrollTop = Math.max(0, e.scrollTop - 250);
    });
    await loaded(page);
    expect(await fromEnd(page)).toBeGreaterThan(100);
    const place = (await readingPlace(page))!;

    await page.locator(FONT_UP).click();
    await page.locator(FONT_UP).click();
    await expect(page.locator(FONT_SIZE)).toContainText("16");
    expect(await stored(page, READER_FONT_KEY)).toBe("16");
    await expect.poll(px).toBeGreaterThan(base);
    // The turn that was being read is still where it was read.
    await expect
      .poll(async () => Math.abs(((await readingPlace(page, place.id))?.offset ?? Number.NaN) - place.offset), { message: `the reading place of ${place.id}` })
      .toBeLessThanOrEqual(PLACE_SLACK_PX);

    await page.locator(FONT_DOWN).click();
    await expect(page.locator(FONT_SIZE)).toContainText("15");
    for (let i = 0; i < 20 && (await page.locator(FONT_DOWN).isEnabled()); i += 1) await page.locator(FONT_DOWN).click();
    await expect(page.locator(FONT_SIZE)).toContainText("10");
    await expect(page.locator(FONT_DOWN)).toBeDisabled();
    expect(await stored(page, READER_FONT_KEY)).toBe("10");
    for (let i = 0; i < 30 && (await page.locator(FONT_UP).isEnabled()); i += 1) await page.locator(FONT_UP).click();
    await expect(page.locator(FONT_SIZE)).toContainText("28");
    await expect(page.locator(FONT_UP)).toBeDisabled();

    // The size itself is the way back to the terminal's size.
    await page.locator(FONT_SIZE).click();
    await expect(page.locator(FONT_SIZE)).toContainText("14");
    expect(await stored(page, READER_FONT_KEY)).toBeNull();
    await expect.poll(px).toBe(base);

    // A chosen size outlives the page.
    await page.locator(FONT_UP).click();
    await page.reload();
    await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await awaitFitSettled(page);
    await openReader(page);
    await expect(page.locator(FONT_SIZE)).toContainText("15");
    expect(grid, "the reader's text size is not the terminal's: no grid request").toEqual([]);
  });
});

test.describe("READER coming back, desktop shell 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });
  const OTHER_ID = "t-e2e-2";

  function termRow(id: string, withSession: boolean): Record<string, unknown> {
    return {
      id,
      harness: withSession ? "claude" : "omp",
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
      session_id: withSession ? SID : null,
      state: "idle",
      blocked: false,
    };
  }

  test("back: a terminal left with its reader open opens it again, at its reading place, when it is switched back to; a reload does not", async ({ page }) => {
    await seedReaderMode(page, "pane");
    await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", tailText: BOX, gridOwner: "local:1" });
    await mockLiveView(page, 40);
    await page.route("**/api/identity", async (route) => {
      const res = await route.fetch();
      const j = (await res.json()) as Record<string, unknown>;
      await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
    });
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.continue();
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ terms: [termRow(TERM_ID, true), termRow(OTHER_ID, false)] }) });
    });
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await awaitFitSettled(page);
    await openReader(page);
    await loaded(page);
    await page.locator(READER_SCROLL).evaluate((e) => {
      e.scrollTop = Math.max(0, e.scrollTop - 250);
    });
    await loaded(page);
    expect(await fromEnd(page)).toBeGreaterThan(100);
    const place = (await readingPlace(page))!;

    // Away, by the switcher's chord with the keyboard in the terminal, and back.
    await page.locator(TEXTAREA).focus();
    await page.keyboard.press("Alt+ArrowDown");
    await expect(page).toHaveURL(new RegExp(`/terminals/${OTHER_ID}$`));
    await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await expect(page.locator(READER)).toHaveCount(0);
    await page.locator(HOST).click();
    await page.keyboard.press("Alt+ArrowUp");
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await expect(page.locator(READER)).toBeVisible({ timeout: 15_000 });
    await expect
      .poll(async () => Math.abs(((await readingPlace(page, place.id))?.offset ?? Number.NaN) - place.offset), { message: `the reading place of ${place.id}`, timeout: 10_000 })
      .toBeLessThanOrEqual(PLACE_SLACK_PX);

    // In memory only: a new page load starts with the reader closed.
    await page.reload();
    await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await page.waitForTimeout(1500);
    await expect(page.locator(READER)).toHaveCount(0);
  });
});
