// ALTSCREEN1 - the web terminal against a synthetic full-screen program on the
// REAL stack (real tmux holder, compiled tap, kb-termd, kb-server, the SPA). The
// program (fixtures/alt_tui.py) enters the alternate screen, turns SGR mouse
// tracking and bracketed paste on, and paints every input event it DECODES, so
// each case asserts what the PROGRAM received, not what the browser sent.
//
// Runs only in the opt-in `terminal-stack` project (KB_E2E_TERMINAL=1, the
// `term-e2e` CI job). All content is synthetic. The program waits on a gate file
// before entering the alternate screen, so the viewer joins on the main screen and
// sees the mode enables LIVE (a viewer that joins mid-alt is seeded without them:
// see the seeded-join cases at the end).

import { test, expect, type APIRequestContext, type Page } from "./test";
import { join } from "node:path";
import {
  Api, bindSession, collectPageErrors, holdGrid, killLaunched, launch, newSid, openPanel, recordSockets, scratch, touch,
  type Harness, type Launched, type Sock,
} from "./terminal-stack/stack";
import {
  altHarness, bufferInfo, cellCenter, evtLines, readScreen, settleLayout, statusRow, xtermPaste, type AltOpts,
} from "./terminal-stack/alt";

interface Ctx {
  api: Api;
  term: Launched;
  sid: string;
  socks: Sock[];
  errs: string[];
  gate: string;
}

const GRID = { cols: 120, rows: 40 };

/**
 * Launch the program (gated), bind a synthetic session, record sockets. The page is NOT opened yet.
 * The grid is held by a local attach: every case here reads cells of the 120x40 screen the program
 * drew, and an opening panel fits a free grid to its window.
 */
async function prepare(page: Page, request: APIRequestContext, o: AltOpts = {}, grid = GRID): Promise<Ctx> {
  const api = new Api(request);
  const gate = o.gate ?? join(scratch("gate"), "go");
  const h: Harness = altHarness({ ...o, gate });
  const term = await launch(api, h, grid);
  await holdGrid(api, term.id);
  const sid = newSid();
  await bindSession(api, sid, term);
  const socks = recordSockets(page);
  const errs = collectPageErrors(page);
  const ctx = { api, term, sid, socks, errs, gate };
  lastCtx = ctx;
  return ctx;
}

/** Open the panel on the main screen, then let the program enter the alternate screen LIVE. */
async function openThenEnterAlt(page: Page, c: Ctx): Promise<void> {
  await openPanel(page, c.sid);
  await expect.poll(async () => (await readScreen(page)).join("\n"), { timeout: 60_000 }).toContain("ALT-WAIT");
  touch(c.gate);
  await waitAlt(page);
  await settleLayout(page);
}

async function waitAlt(page: Page): Promise<void> {
  await expect
    .poll(async () => (await readScreen(page)).includes("ALT-READY"), { timeout: 60_000, message: "the program painted ALT-READY" })
    .toBe(true);
  expect((await bufferInfo(page))?.type).toBe("alternate");
}

const has = (page: Page, re: RegExp) => async (): Promise<boolean> => (await evtLines(page)).some((l) => re.test(l));

/** Every input frame the page has sent so far, decoded. */
const sentInput = (c: Ctx): string[] =>
  c.socks.flatMap((s) => s.tx).map((f) => {
    try {
      return (JSON.parse(String(f)) as { data?: string }).data ?? "";
    } catch {
      return "";
    }
  });

const focusTerminal = (page: Page) => page.locator(".xterm-helper-textarea").focus();

let lastCtx: Ctx | null = null;

test.afterEach(async ({ page, request }, testInfo) => {
  // Evidence for a red case: what the viewer shows and what it sent (printed in the CI log).
  if (testInfo.status !== testInfo.expectedStatus) {
    try {
      const screen = (await readScreen(page)).filter((l) => l !== "").slice(0, 30).join("\n");
      const info = await bufferInfo(page);
      const sent = lastCtx ? sentInput(lastCtx).map((d) => JSON.stringify(d)).slice(-30).join(" ") : "";
      console.log(`ALTSCREEN1 evidence for "${testInfo.title}"\nbuffer=${JSON.stringify(info)}\nscreen:\n${screen}\nsent: ${sent}`);
    } catch {
      // best effort
    }
  }
  lastCtx = null;
  await killLaunched(new Api(request));
});

test("a: a wheel over the grid reaches the program as SGR wheel reports at that cell", async ({ page, request }) => {
  test.setTimeout(240_000);
  const c = await prepare(page, request);
  await openThenEnterAlt(page, c);
  const { x, y } = await cellCenter(page, 20, 10);
  await page.mouse.move(x, y);
  await page.mouse.wheel(0, -120);
  await expect.poll(has(page, /^wheel-up 20,10$/), { timeout: 30_000 }).toBe(true);
  await page.mouse.wheel(0, 120);
  await expect.poll(has(page, /^wheel-down 20,10$/), { timeout: 30_000 }).toBe(true);
  expect(c.errs).toEqual([]);
});

test("a2: a wheel over the panel chrome becomes wheel reports at the middle of the grid, not a dead scrollLines", async ({ page, request }) => {
  test.setTimeout(240_000);
  const c = await prepare(page, request);
  await openThenEnterAlt(page, c);
  // Chrome that is always drawn: the title bar (the status sentence is a transient chip over the view now,
  // and its element a zero-height anchor).
  const bar = page.locator('[data-testid="kb-term-bar"]');
  const box = await bar.boundingBox();
  expect(box, "the title bar is on the page").not.toBeNull();
  await page.mouse.move(box!.x + box!.width / 2, box!.y + box!.height / 2);
  await page.mouse.wheel(0, -120);
  // Middle of a 120x40 grid.
  await expect.poll(has(page, /^wheel-up 60,20$/), { timeout: 30_000 }).toBe(true);
});

test("b: a click reaches the program at the clicked cell, tolerance 0", async ({ page, request }) => {
  test.setTimeout(240_000);
  const c = await prepare(page, request);
  await openThenEnterAlt(page, c);
  const { x, y } = await cellCenter(page, 37, 12);
  await page.mouse.click(x, y);
  await expect.poll(has(page, /^click 37,12$/), { timeout: 30_000 }).toBe(true);
  await expect.poll(has(page, /^release 37,12$/), { timeout: 30_000 }).toBe(true);
});

test("c: a grid change repaints the program at the new size", async ({ page, request }) => {
  test.setTimeout(240_000);
  const c = await prepare(page, request);
  await openThenEnterAlt(page, c);
  await expect.poll(() => statusRow(page), { timeout: 30_000 }).toContain("rows=40 cols=120");
  const r = await c.api.json<{ cols: number; rows: number }>("POST", `/api/terms/${c.term.id}/take-size`, { data: { cols: 100, rows: 30 } });
  expect(r.status, JSON.stringify(r.body)).toBe(200);
  await expect.poll(() => statusRow(page), { timeout: 60_000, message: "the program saw SIGWINCH and repainted" }).toContain("rows=30 cols=100");
  expect(await readScreen(page)).toHaveLength(30);
});

test("d: leaving the alternate screen (default exit) gives the wheel back to scroll-back, and sends no reports", async ({ page, request }) => {
  test.setTimeout(240_000);
  const c = await prepare(page, request, { history: 150 });
  await openThenEnterAlt(page, c);
  await focusTerminal(page);
  await page.keyboard.press("q");
  await expect.poll(async () => (await bufferInfo(page))?.type, { timeout: 30_000 }).toBe("normal");
  await expect.poll(async () => (await readScreen(page)).join("\n"), { timeout: 30_000 }).toContain("ALT-EXIT");
  const before = await bufferInfo(page);
  expect(before!.baseY, "main-screen scroll-back exists").toBeGreaterThan(50);
  expect(before!.viewportY, "at the bottom").toBe(before!.baseY);
  const sentBefore = sentInput(c).length;
  const { x, y } = await cellCenter(page, 20, 10);
  await page.mouse.move(x, y);
  await page.mouse.wheel(0, -600);
  await expect.poll(async () => (await bufferInfo(page))!.viewportY, { timeout: 20_000 }).toBeLessThan(before!.baseY);
  expect(sentInput(c).slice(sentBefore).filter((d) => /\x1b\[<\d+;/.test(d)), "no mouse report left the viewer").toEqual([]);
});

test("e: a program that dies WITHOUT resetting its mouse modes does not leave the main screen in mouse mode", async ({ page, request }) => {
  test.setTimeout(240_000);
  const c = await prepare(page, request, { history: 150, noReset: true });
  await openThenEnterAlt(page, c);
  await focusTerminal(page);
  await page.keyboard.press("q");
  await expect.poll(async () => (await bufferInfo(page))?.type, { timeout: 30_000 }).toBe("normal");
  await expect.poll(async () => (await readScreen(page)).join("\n"), { timeout: 30_000 }).toContain("ALT-EXIT");
  const before = await bufferInfo(page);
  const sentBefore = sentInput(c).length;
  const { x, y } = await cellCenter(page, 20, 10);
  await page.mouse.move(x, y);
  await page.mouse.wheel(0, -600);
  // A viewer stuck in mouse mode would send SGR reports to nobody and never scroll.
  await expect.poll(async () => (await bufferInfo(page))!.viewportY, { timeout: 20_000 }).toBeLessThan(before!.baseY);
  expect(sentInput(c).slice(sentBefore).filter((d) => /\x1b\[<\d+;/.test(d)), "no mouse report left the viewer").toEqual([]);
  // Keystrokes are unaffected.
  await focusTerminal(page);
  await page.keyboard.type("k");
  await expect.poll(() => sentInput(c).slice(sentBefore).includes("k"), { timeout: 10_000 }).toBe(true);
});

test("f: a bracketed paste into the alternate screen reaches the program as one paste", async ({ page, request }) => {
  test.setTimeout(240_000);
  const c = await prepare(page, request);
  await openThenEnterAlt(page, c);
  await focusTerminal(page);
  await xtermPaste(page, "hello");
  await expect.poll(has(page, /^paste 5b hello$/), { timeout: 30_000 }).toBe(true);
});

test("g: after a reload mid-alt the alternate screen is shown and keys reach the program", async ({ page, request }) => {
  test.setTimeout(240_000);
  const c = await prepare(page, request);
  await openThenEnterAlt(page, c);
  // The program is now idle on the alternate screen. A fresh join is a SEEDED join.
  await page.goto("about:blank");
  await openPanel(page, c.sid);
  await waitAlt(page);
  await focusTerminal(page);
  await page.keyboard.type("k");
  await expect.poll(has(page, /^key k$/), { timeout: 30_000 }).toBe(true);
  // Observed, not asserted here (g1 asserts it): does the wheel still reach the program after a seeded join?
  const { x, y } = await cellCenter(page, 20, 10);
  await page.mouse.move(x, y);
  await page.mouse.wheel(0, -120);
  await page.waitForTimeout(3_000);
  const arrived = (await evtLines(page)).some((l) => l.startsWith("wheel-up"));
  console.log(`ALTSCREEN1 wheel-after-seeded-join: ${arrived ? "arrived" : "lost"}`);
  test.info().annotations.push({ type: "wheel-after-seeded-join", description: arrived ? "arrived" : "lost (a regression: the seed must restore the mouse modes)" });
  expect(c.errs).toEqual([]);
});

// FSR2: a viewer that joins while a program is idle on the alternate screen gets its wheel
// and clicks WITHOUT the program re-asserting anything: the tap seed restores the pane's
// mouse tracking + encoding after the alt composition (tap/src/seed.ts), and the reseed mode
// capture carries the tmux mouse flags (tap/src/reseed.ts). Case g2 is the other route (the
// program re-asserts on resize); both must keep working.
test("g1: a seeded join mid-alt keeps wheel and click working", async ({ page, request }) => {
  test.setTimeout(240_000);
  const c = await prepare(page, request);
  await openThenEnterAlt(page, c);
  await page.goto("about:blank");
  await openPanel(page, c.sid);
  await waitAlt(page);
  await settleLayout(page);
  const { x, y } = await cellCenter(page, 20, 10);
  await page.mouse.move(x, y);
  await page.mouse.wheel(0, -120);
  await expect.poll(has(page, /^wheel-up 20,10$/), { timeout: 30_000 }).toBe(true);
  await page.mouse.click(x, y);
  await expect.poll(has(page, /^click 20,10$/), { timeout: 30_000 }).toBe(true);
});

test("g2: a program that re-asserts its mouse modes on resize brings the wheel back after a seeded join", async ({ page, request }) => {
  test.setTimeout(240_000);
  const c = await prepare(page, request, { reassertMouse: true });
  await openThenEnterAlt(page, c);
  await page.goto("about:blank");
  await openPanel(page, c.sid);
  await waitAlt(page);
  const r = await c.api.json<{ cols: number; rows: number }>("POST", `/api/terms/${c.term.id}/take-size`, { data: { cols: 100, rows: 30 } });
  expect(r.status, JSON.stringify(r.body)).toBe(200);
  await expect.poll(() => statusRow(page), { timeout: 60_000 }).toContain("rows=30 cols=100");
  const { x, y } = await cellCenter(page, 20, 10);
  await page.mouse.move(x, y);
  await page.mouse.wheel(0, -120);
  await expect.poll(has(page, /^wheel-up 20,10$/), { timeout: 30_000 }).toBe(true);
});

// COPYKEYS: the clipboard under a program that asks for every mouse move (the full-screen agents do). Real keys and
// a real clipboard: a synthetic paste event would not show that the key itself reached the program.
test("h: a Shift-drag selection survives the mouse moves, and Ctrl+C copies it instead of stopping the program", async ({ page, request, context }) => {
  test.setTimeout(240_000);
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  const c = await prepare(page, request, { anyMotion: true });
  await openThenEnterAlt(page, c);
  // Row 2 always reads ALT-READY.
  const from = await cellCenter(page, 1, 2);
  const to = await cellCenter(page, 12, 2);
  // Left of the cell's middle, from where a selection would begin with the next cell.
  await page.mouse.move(from.x - 2, from.y);
  await expect.poll(has(page, /^move 1,2$/), { timeout: 30_000, message: "moves without a button reach the program" }).toBe(true);
  await page.keyboard.down("Shift");
  await page.mouse.down();
  await page.mouse.move(to.x, to.y, { steps: 6 });
  await page.mouse.up();
  await page.keyboard.up("Shift");
  for (const row of [6, 9, 14]) {
    const at = await cellCenter(page, 30, row);
    await page.mouse.move(at.x, at.y);
  }
  await page.keyboard.press("Control+c");
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText()), { timeout: 10_000 }).toBe("ALT-READY");
  // Copied and cleared: the moves are the program's again.
  await expect
    .poll(async () => {
      const at = await cellCenter(page, 40, 16);
      await page.mouse.move(at.x, at.y);
      const back = await cellCenter(page, 41, 17);
      await page.mouse.move(back.x, back.y);
      return has(page, /^move 41,17$/)();
    }, { timeout: 30_000 })
    .toBe(true);
  expect((await evtLines(page)).filter((l) => /^key ctrl-/i.test(l)), "the program got no control key").toEqual([]);
  expect(sentInput(c).filter((d) => d.includes("\x03")), "no ^C left the viewer").toEqual([]);
  expect(c.errs).toEqual([]);
});

test("i: the real Ctrl+V key is one bracketed paste for the program, and no 0x16", async ({ page, request, context }) => {
  test.setTimeout(240_000);
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  const c = await prepare(page, request, { anyMotion: true });
  await openThenEnterAlt(page, c);
  await page.evaluate(() => navigator.clipboard.writeText("from the clipboard"));
  await focusTerminal(page);
  await page.keyboard.press("Control+v");
  await expect.poll(has(page, /^paste 18b from the clipboard$/), { timeout: 30_000 }).toBe(true);
  expect((await evtLines(page)).filter((l) => l.startsWith("paste "))).toHaveLength(1);
  expect((await evtLines(page)).filter((l) => /^key ctrl-/i.test(l)), "the program got no control key").toEqual([]);
  expect(sentInput(c).filter((d) => d.includes("\x16")), "no 0x16 left the viewer").toEqual([]);
  expect(c.errs).toEqual([]);
});
