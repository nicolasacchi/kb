import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";
import { BOX, announceCapture, beatSession, mockLiveView, type LiveView } from "./fixtures/conv-view-mock";
import { strayStops, tabStops, takesFocus } from "./fixtures/tab-walk";
import {
  BAR_CONVERSATION,
  PANEL,
  READER,
  READER_BAR,
  READER_CLOSE,
  READER_FONT_KEY,
  READER_FULL_KEY,
  READER_SCROLL,
  READER_WIDTH_KEY,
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
//   width   the text is as wide as the reader drags it, and what is read stays where it is;
//   run     arming Run leaves its button where it is, and the Escape that disarms it is not the agent's;
//   cover   full screen, Tab stays in the panel and the page behind it takes no focus;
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
 * grid request seen here was caused by the reader. `idle`: the session waits for input. `lastText`: what the
 * last turn says.
 */
async function open(
  page: Page,
  o: { turns?: number; mode?: ReaderMode; shell?: boolean; working?: boolean; idle?: boolean; lastText?: string } = {},
): Promise<Opened> {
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
  if (o.idle) await mockIdle(page);
  const view = await mockLiveView(page, o.turns ?? 40, 0, o.lastText);
  await page.goto(`${BASE}/${o.shell ? "terminals" : "term"}/${TERM_ID}`);
  await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await awaitFitSettled(page);
  return { stats, view, grid };
}

/** The live-status row of a session that is bound to this terminal and waits for input. */
async function mockIdle(page: Page): Promise<void> {
  const row = {
    session_id: SID,
    harness: "claude",
    holder: "agent",
    state: "waiting",
    source: "hook",
    confidence: "observed",
    since_unix: 1760000000,
    since_secs: 10,
    resume: "",
    blocked: false,
    term: TERM_ID,
  };
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ sessions: [row] }) }),
  );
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

  for (const [where, up] of [["above the end", 300], ["at the end", 0]] as const)
  test(`copy, ${where}: a mouse selection survives a new turn and the text under it does not move; Ctrl+C copies it and is not sent to the agent; a typed character goes to the prompt`, async ({ page, context, request }) => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    const { stats, view } = await open(page, { turns: 24 });
    await beatSession(request, "start");
    await openReader(page);
    await expect(page.locator(READER)).toContainText("synthetic answer 23");
    // A selection drawn by the mouse across one line of an answer. At the end the browser moves the list too
    // when the line of chrome above it goes.
    await page.locator(READER_SCROLL).evaluate((e, by) => {
      e.scrollTop = Math.max(0, e.scrollTop - by);
    }, up);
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

// Wide enough for a code box to grow to the right of the text column, which is where a moved button would go.
test.describe("READER run, desktop 1600x800", () => {
  test.use({ viewport: { width: 1600, height: 800 }, reducedMotion: "reduce" });

  // One command over three lines: joined, as the armed button shows it, it is far wider than the code.
  const PARTS = [
    "synthetic-tool --first-option alpha-alpha-alpha-alpha-alpha",
    "--second-option beta-beta-beta-beta-beta-beta-beta-beta",
    "--third-option gamma-gamma-gamma-gamma-gamma-gamma",
  ];
  const LAST_TEXT = `Run this synthetic command:\n\n\`\`\`sh\n${PARTS.join(" \\\n")}\n\`\`\`\n`;

  test("run: arming Run full screen leaves the button under the pointer; the Escape that disarms it is not typed in the terminal, the next one is", async ({ page }) => {
    const { stats } = await open(page, { mode: "full", idle: true, lastText: LAST_TEXT });
    await openReader(page);
    expect(await readerMode(page)).toBe("full");
    const run = page.locator(`${READER} [data-testid="convmd-run"]`);
    const line = page.locator(`${READER} [data-testid="convmd-run-status"]`);
    await expect(run).toHaveText("Run");
    await expect(run).not.toHaveAttribute("aria-disabled", /.*/, { timeout: 15_000 });
    await expect.poll(() => atEnd(page)).toBe(true);

    // `hover` waits until the button stands still, and puts the pointer on its middle.
    await run.hover();
    const before = (await run.boundingBox())!;
    const pointer = { x: before.x + before.width / 2, y: before.y + before.height / 2 };
    await page.mouse.click(pointer.x, pointer.y);
    await expect(run).toHaveAttribute("data-armed", /.*/);
    await expect(run).toHaveText("Confirm");
    await expect(line).toHaveText(`!${PARTS.join(" ")}`);
    await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
    // The word is longer, so the button grows to the left; its right edge, its top and its height stay.
    const after = (await run.boundingBox())!;
    const note = JSON.stringify({ before, after });
    expect(Math.abs(after.x + after.width - (before.x + before.width)), `the right edge moved: ${note}`).toBeLessThanOrEqual(1);
    expect(Math.abs(after.y - before.y), `the top moved: ${note}`).toBeLessThanOrEqual(1);
    expect(Math.abs(after.height - before.height), `the height changed: ${note}`).toBeLessThanOrEqual(1);
    expect(await run.evaluate((el, p) => el.contains(document.elementFromPoint(p.x, p.y)), pointer), `the pointer is on Confirm: ${note}`).toBe(true);

    // The press left the keyboard in the terminal: this Escape would be the agent's interrupt.
    await expect(page.locator(TEXTAREA)).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(run).not.toHaveAttribute("data-armed", /.*/);
    await page.keyboard.press("Escape");
    // The "z" comes after both: once it is there, everything typed before it is too.
    await page.keyboard.type("z");
    await expect.poll(() => typedInto(stats)).toContain("z");
    expect(typedInto(stats), "one Escape for the button, one for the agent").toBe("\u001bz");
    await expect(page.locator(READER)).toBeVisible();
  });
});

// Room for well over the reading width (100 characters) at the terminal's 14 px.
test.describe("READER width, desktop 1700x900", () => {
  test.use({ viewport: { width: 1700, height: 900 }, reducedMotion: "reduce" });

  const WIDE_TEXT = [
    // Tall, so that there is text under the place that is read at every width.
    ...Array.from({ length: 8 }, (_, i) => `Synthetic paragraph ${i}. ${"words that wrap at the width of the column ".repeat(12)}`),
    `\`\`\`sh\nsynthetic-tool ${"--a-long-option value ".repeat(20)}\n\`\`\``,
    "| one | two | three | four |\n|---|---|---|---|\n| " + Array.from({ length: 4 }, () => "a cell with a good many words in it that has to wrap somewhere").join(" | ") + " |",
    `unbroken-${"x".repeat(260)}`,
  ].join("\n\n");
  const LEFT = '[data-testid="convview-edge-left"]';
  const RIGHT = '[data-testid="convview-edge-right"]';
  const WIDTH = '[data-testid="convview-width"]';

  /** The column between its two edges, the list's own box, and every part of the text that leaves the list. */
  const layout = (page: Page): Promise<{ width: number; middle: number; list: number; listMiddle: number; sideways: number; out: string[]; prosePast: number }> =>
    page.evaluate(
      (sel) => {
        const list = document.querySelector<HTMLElement>(sel.scroll)!;
        const box = list.getBoundingClientRect();
        const [l, r] = [document.querySelector(sel.left)!.getBoundingClientRect().right, document.querySelector(sel.right)!.getBoundingClientRect().left];
        const parts = Array.from(list.querySelectorAll<HTMLElement>(".kb-convview__turn, .kb-convview__turnhead, .kb-cvmd > *"));
        const prose = Array.from(list.querySelectorAll<HTMLElement>(".kb-cvmd > p"));
        return {
          width: r - l,
          middle: (l + r) / 2,
          list: list.clientWidth,
          listMiddle: box.left + list.clientWidth / 2,
          sideways: list.scrollWidth - list.clientWidth,
          out: parts.filter((p) => p.getBoundingClientRect().right > box.left + list.clientWidth + 1 || p.getBoundingClientRect().left < box.left - 1).map((p) => p.className),
          prosePast: Math.max(...prose.map((p) => p.getBoundingClientRect().right - r)),
        };
      },
      { scroll: READER_SCROLL, left: LEFT, right: RIGHT },
    );
  const fits = async (page: Page, what: string): Promise<number> => {
    const m = await layout(page);
    const note = `${what}: ${JSON.stringify(m)}`;
    expect(m.sideways, note).toBeLessThanOrEqual(0);
    expect(m.out, note).toEqual([]);
    expect(m.prosePast, note).toBeLessThanOrEqual(1);
    expect(Math.abs(m.middle - m.listMiddle), `centred, ${note}`).toBeLessThanOrEqual(1);
    return m.width;
  };

  test("width: an edge is dragged and stays under the pointer, the turn being read stays, a reload keeps it; least, reading and full width hold everything; the grid is not asked", async ({ page }) => {
    const { grid } = await open(page, { mode: "full", lastText: WIDE_TEXT });
    await openReader(page);
    await loaded(page);
    const before = await termGrid(page);
    const reading = await fits(page, "the reading width");
    expect(await stored(page, READER_WIDTH_KEY)).toBeNull();

    // Read from the start of a turn in the middle of what is loaded.
    await page.locator(READER_SCROLL).evaluate((e) => {
      e.scrollTop = Math.max(0, e.scrollTop - 1_200);
    });
    await loaded(page);
    const near = (await readingPlace(page))!;
    await page.locator(READER_SCROLL).evaluate((e, by) => {
      e.scrollTop += by;
    }, near.offset);
    await page.waitForTimeout(200);
    const place = (await readingPlace(page, near.id))!;
    expect(Math.abs(place.offset)).toBeLessThanOrEqual(2);
    expect(await atEnd(page)).toBe(false);

    // Seen under the pointer only.
    const line = (): Promise<string> => page.locator(LEFT).evaluate((e) => getComputedStyle(e, "::before").opacity);
    expect(await line()).toBe("0");
    const edge = (await page.locator(LEFT).boundingBox())!;
    const from = { x: edge.x + edge.width / 2, y: edge.y + edge.height / 2 };
    await page.mouse.move(from.x, from.y);
    await expect.poll(line).toBe("1");
    await page.mouse.down();
    for (let i = 1; i <= 10; i += 1) {
      await page.mouse.move(from.x - 12 * i, from.y);
      await page.waitForTimeout(20);
      const now = (await readingPlace(page, place.id))!;
      expect(Math.abs(now.offset - place.offset), `the turn being read, ${12 * i} px on`).toBeLessThanOrEqual(2);
    }
    expect(await stored(page, READER_WIDTH_KEY), "nothing is stored before the end of the drag").toBeNull();
    const moved = (await page.locator(LEFT).boundingBox())!;
    expect(Math.abs(moved.x + moved.width / 2 - (from.x - 120)), "the edge is under the pointer").toBeLessThanOrEqual(1);
    await page.mouse.up();
    const wide = await fits(page, "dragged");
    expect(Math.abs(wide - reading - 240)).toBeLessThanOrEqual(2);
    await page.waitForTimeout(300);
    expect(Math.abs((await readingPlace(page, place.id))!.offset - place.offset)).toBeLessThanOrEqual(2);

    await page.reload();
    await expect(page.locator(HOST)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await awaitFitSettled(page);
    await openReader(page);
    await loaded(page);
    await expect(page.locator(LEFT)).toBeAttached();
    expect(Math.abs((await fits(page, "after a reload")) - wide)).toBeLessThanOrEqual(1);
    await expect.poll(() => atEnd(page)).toBe(true);

    // Followed at its end, it stays there at every width. The keyboard is on the right edge.
    await page.locator(RIGHT).focus();
    await page.keyboard.press("Home");
    await expect(page.locator(RIGHT)).toHaveAttribute("aria-valuetext", "60 characters per line");
    await expect.poll(() => atEnd(page)).toBe(true);
    expect(await fits(page, "the least width")).toBeLessThan(reading);
    await page.locator(LEFT).dblclick();
    await expect.poll(() => stored(page, READER_WIDTH_KEY)).toBeNull();
    expect(Math.abs((await fits(page, "a double click")) - reading)).toBeLessThanOrEqual(1);

    // Full is all the room, in this window and in another one.
    await page.locator(WIDTH).click();
    await expect(page.locator(WIDTH)).toHaveAccessibleName("Reading width");
    for (const width of [1700, 1300]) {
      await page.setViewportSize({ width, height: 900 });
      await expect.poll(() => layout(page).then((m) => Math.round(m.list - m.width)), { message: `only the list's padding is left at ${width}` }).toBe(32);
      await fits(page, `the full width at ${width}`);
      await expect.poll(() => atEnd(page)).toBe(true);
    }
    await page.locator(WIDTH).click();
    expect(Math.abs((await fits(page, "back to the reading width")) - reading)).toBeLessThanOrEqual(1);

    // The right edge can be taken beside a prompt too: its band is only painted there.
    const besidePrompt = (): Promise<string | null | undefined> =>
      page.evaluate(
        (sel) => {
          const prompt = Array.from(document.querySelectorAll(`${sel.scroll} .kb-convview__turn--human`)).at(-1)!;
          prompt.scrollIntoView({ block: "center" });
          const [strip, band] = [document.querySelector(sel.right)!.getBoundingClientRect(), prompt.getBoundingClientRect()];
          return document.elementFromPoint(strip.left + strip.width / 2, band.top + band.height / 2)?.getAttribute("data-testid");
        },
        { scroll: READER_SCROLL, right: RIGHT },
      );
    await expect.poll(besidePrompt).toBe("convview-edge-right");
    expect(await termGrid(page), "the terminal keeps its grid").toEqual(before);
    expect(grid).toEqual([]);
  });
});

// 1440 wide: the terminals list and the right panel both have their room beside the terminal.
test.describe("READER covers the page, desktop shell 1440x720", () => {
  test.use({ viewport: { width: 1440, height: 720 }, reducedMotion: "reduce" });

  test("cover: full screen, Tab and Shift+Tab stay in the panel and the page takes no focus; Show in the pane and Close give the page back", async ({ page }) => {
    // The terminals list open on the left. Screen reader mode: there xterm lets Shift+Tab leave the terminal,
    // which is the first stop of the panel.
    await page.addInitScript(() => {
      window.localStorage.setItem("kb-term-switch-open", "1");
      window.localStorage.setItem("kb-term-screen-reader", "1");
    });
    await open(page, { shell: true, mode: "full" });
    const list = page.locator('[data-testid="hub-switcher"] [data-switch-row]').first();
    const panels = page.locator('[data-testid="term-shell"] [role="tab"][aria-selected="true"]');
    await expect(list).toBeVisible();
    await expect(panels).toBeVisible();
    const pageTakesFocus = async (): Promise<boolean[]> => [await takesFocus(list), await takesFocus(panels)];
    expect(await pageTakesFocus()).toEqual([true, true]);

    await openReader(page);
    expect(await readerMode(page)).toBe("full");
    expect(await pageTakesFocus(), "the page behind the reader takes no focus").toEqual([false, false]);
    // From the panel's last stop onwards, and from its first one back.
    const last = page.locator('[data-testid="convview-divider"]');
    await last.focus();
    await expect(last).toBeFocused();
    expect(strayStops(await tabStops(page, PANEL, "Tab", 6))).toEqual([]);
    await page.locator(TEXTAREA).focus();
    await expect(page.locator(TEXTAREA)).toBeFocused();
    expect(strayStops(await tabStops(page, PANEL, "Shift+Tab", 6))).toEqual([]);

    await expect(page.locator(FULL)).toHaveAttribute("aria-label", "Show in the pane");
    await page.locator(FULL).click();
    await expect.poll(() => readerMode(page)).toBe("pane");
    await expect.poll(pageTakesFocus).toEqual([true, true]);

    await page.locator(FULL).click();
    await expect.poll(() => readerMode(page)).toBe("full");
    await expect.poll(pageTakesFocus).toEqual([false, false]);
    await closeReader(page);
    await expect.poll(pageTakesFocus).toEqual([true, true]);
  });

  test("KEYJUMP: over the whole window, where there is no title bar, the key opens the list of terminals above it; Escape gives the keyboard back", async ({ page }) => {
    const { stats } = await open(page, { shell: true, mode: "full" });
    await openReader(page);
    expect(await readerMode(page)).toBe("full");
    const pop = page.getByTestId("kb-term-switcher-pop");
    const field = page.getByTestId("kb-term-switcher-field");
    for (const at of [page.locator(READER_CLOSE), page.locator(TEXTAREA)]) {
      await at.focus();
      await page.keyboard.press("Alt+j");
      await expect(field).toBeFocused();
      await expect(pop).toBeInViewport({ ratio: 1 });
      // Nothing of the reader lies over it, and nothing else of the title bar came with it.
      const hit = await field.evaluate((el) => {
        const b = el.getBoundingClientRect();
        return document.elementFromPoint(b.x + b.width / 2, b.y + b.height / 2) === el;
      });
      expect(hit).toBe(true);
      await expect(page.getByTestId("kb-term-switcher-btn")).toBeHidden();
      await expect(page.locator(BAR_CONVERSATION)).toBeHidden();
      await page.keyboard.press("Escape");
      await expect(pop).toHaveCount(0);
      await expect(at).toBeFocused();
    }
    expect(await readerMode(page)).toBe("full");
    expect(typedInto(stats)).toBe("");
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
