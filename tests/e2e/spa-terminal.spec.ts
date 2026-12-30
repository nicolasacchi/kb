import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { agentsAnswer, mockAgents } from "./fixtures/agents-mock";
import { installFakeTerminal, SID } from "./fixtures/fake-tap.mjs";

// T14 — desktop terminal panel on /sessions/:sid (CHROMIUM ONLY; the
// firefox project runs only /@selection/ titles and this spec carries no
// marker). Transport is `fixtures/fake-tap.mjs` (page.route for the card,
// list and ticket endpoints, page.routeWebSocket for the stream). All
// content is synthetic (numbered lines L000001..LNNNNNN).

type BufInfo = {
  lines: string[];
  baseY: number;
  rows: number;
  length: number;
  phase: string;
  offset: string;
  resets: string;
  gaps: string;
  width: string | null;
  cellWidths: number[];
};

async function bufferInfo(page: Page): Promise<BufInfo> {
  return page.evaluate(() => {
    const el = document.querySelector("[data-kb-term]") as unknown as {
      __kbTerm: {
        buffer: {
          active: {
            length: number;
            baseY: number;
            getLine(y: number): {
              translateToString(t: boolean): string;
              getCell(x: number): { getWidth(): number } | undefined;
            } | null;
          };
        };
        rows: number;
      };
    } | null;
    const term = el?.__kbTerm;
    const host = document.querySelector("[data-kb-term]") as unknown as {
      getAttribute(n: string): string | null;
    };
    const buf = term?.buffer.active;
    const lines: string[] = [];
    if (buf) {
      for (let i = 0; i < buf.length; i += 1) {
        const line = buf.getLine(i);
        const text = line ? line.translateToString(true) : "";
        if (text) lines.push(text);
      }
    }
    const cellWidths: number[] = [];
    if (buf) {
      for (let x = 0; x < 40; x += 1) {
        cellWidths.push(buf.getLine(0)?.getCell(x)?.getWidth() ?? -1);
      }
    }
    return {
      lines,
      baseY: buf?.baseY ?? -1,
      rows: term?.rows ?? -1,
      length: buf?.length ?? -1,
      phase: host?.getAttribute("data-kb-term-phase") ?? "?",
      offset: host?.getAttribute("data-kb-term-offset") ?? "?",
      resets: host?.getAttribute("data-kb-term-resets") ?? "?",
      gaps: host?.getAttribute("data-kb-term-gaps") ?? "?",
      width: host?.getAttribute("data-kb-term-width") ?? null,
      cellWidths,
    };
  });
}

async function openTerminal(
  page: Page,
  beforeSlot?: () => Promise<void>,
): Promise<unknown[]> {
  const errors: unknown[] = [];
  page.on("pageerror", (e) => errors.push(e));
  // Surface uncaught page errors in the CI log even when the panel mounts:
  // a createTerminal throw currently shows up only as missing scrollback.
  page.on("pageerror", (e) => console.log(`[t14-pageerror] ${String(e).slice(0, 900)}`));
  page.on("console", (m) => errors.push(`${m.type()}: ${m.text()}`));
  page.on("requestfailed", (r) => errors.push(`reqfail: ${r.url()} ${r.failure()?.errorText ?? ""}`));
  page.on("response", (r) => {
    if (r.status() >= 400) errors.push(`http-${r.status()}: ${r.url()}`);
  });
  await page.goto(`${BASE}/sessions/${SID}`);
  if (beforeSlot) await beforeSlot();
  await expect(page.locator('[data-testid="continue-in-terminal"]')).toBeVisible({ timeout: 15_000 });
  await page.locator('[data-testid="continue-in-terminal"]').click();
  try {
    await expect(page.locator('[data-kb-term]')).toBeVisible({ timeout: 15_000 });
  } catch (e) {
    const bodyLen = await page.evaluate(() => document.body.innerHTML.length);
    // eslint-disable-next-line no-console
    console.log(`[t14-open] bodyLen=${bodyLen} errors=${JSON.stringify(errors.map(String)).slice(0, 4000)}`);
    throw e;
  }
  return errors;
}

test.describe("T14 — desktop terminal panel", () => {
  test("open + scrollback: seed renders L000001..LTOTAL once each, highest == total", async ({
    page,
  }) => {
    const TOTAL = 2000;
    const stats = await installFakeTerminal(page, { total: TOTAL, seedLines: 500 });
    await mockAgents(page, agentsAnswer("none"));
    // Belt-and-braces lazy assertion: no panel-chunk / xterm request
    // before the click.
    const requests: string[] = [];
    page.on("request", (r) => requests.push(r.url()));
    // Only failures that belong to the terminal count: uncaught page errors,
    // failed requests and >=400 answers on /api/terms. (The fake serves no
    // session-detail endpoints, so unrelated card 404s and GL driver
    // warnings are expected noise.)
    const errors: unknown[] = [];
    page.on("pageerror", (e) => errors.push(e));
    page.on("requestfailed", (r) => {
      if (/\/api\/terms/.test(r.url())) errors.push(`reqfail: ${r.url()}`);
    });
    page.on("response", (r) => {
      if (r.status() >= 400 && /\/api\/terms/.test(r.url())) {
        errors.push(`http-${r.status()}: ${r.url()}`);
      }
    });
    await page.goto(`${BASE}/sessions/${SID}`);
    await expect(page.locator('[data-testid="continue-in-terminal"]')).toBeVisible({ timeout: 15_000 });
    const beforeClick = requests.filter((u) => /TerminalPanel|xterm/i.test(u));
    expect(beforeClick, "panel chunk must not load before click").toEqual([]);
    await page.locator('[data-testid="continue-in-terminal"]').click();
    await expect(page.locator('[data-kb-term]')).toBeVisible({ timeout: 15_000 });
    await expect
      .poll(async () => (await bufferInfo(page)).lines.length, { timeout: 30_000 })
      .toBe(TOTAL);
    const info = await bufferInfo(page);
    expect(info.lines).toHaveLength(TOTAL);
    for (let i = 0; i < TOTAL; i += 1) {
      expect(info.lines[i]).toBe(`L${String(i + 1).padStart(6, "0")}`);
    }
    // Highest line == total, zero-padded like every line above.
    expect(info.lines[TOTAL - 1]).toBe(`L${String(TOTAL).padStart(6, "0")}`);
    expect(info.baseY + info.rows).toBeGreaterThanOrEqual(TOTAL);
    expect(info.width).toBe("unicode-graphemes");

    expect(stats.tickets).toBe(1);
    expect(stats.sockets).toBe(1);
    const headers = stats.ticketRequests[0].headers;
    expect(headers["x-kb-intent"]).toBe("terminal");
    expect(headers["origin"]).toContain("127.0.0.1");
    expect(headers["authorization"]).toBeUndefined();
    expect(stats.froms[0]).toBeNull();
    expect(errors, "no page errors after live").toEqual([]);
  });

  test("resume: 4 abrupt drops, from strictly increasing, gaps=0, resets=1", async ({
    page,
  }) => {
    const TOTAL = 2000;
    const stats = await installFakeTerminal(page, {
      total: TOTAL,
      seedLines: 500,
      drops: 4,
      dropEvery: 1024,
    });
    await openTerminal(page);
    await expect
      .poll(async () => (await bufferInfo(page)).lines.length, { timeout: 60_000 })
      .toBe(TOTAL);
    const info = await bufferInfo(page);
    expect(info.gaps).toBe("0");
    expect(info.resets).toBe("1");
    expect(stats.tickets).toBe(stats.sockets);
    const froms = stats.froms.filter((f) => f !== null) as number[];
    expect(froms.length).toBeGreaterThan(0);
    for (let i = 1; i < froms.length; i += 1) {
      expect(froms[i]).toBeGreaterThan(froms[i - 1]);
    }
    expect(new Set(stats.ticketRequests.map((r) => r.headers["x-kb-intent"]))).toEqual(
      new Set(["terminal"]),
    );
  });

  test("37-byte rewind overlap is absorbed", async ({ page }) => {
    const TOTAL = 1000;
    const stats = await installFakeTerminal(page, {
      total: TOTAL,
      seedLines: 300,
      drops: 1,
      dropEvery: 777,
      rewind: 37,
    });
    await openTerminal(page);
    await expect
      .poll(async () => (await bufferInfo(page)).lines.length, { timeout: 30_000 })
      .toBe(TOTAL);
    const info = await bufferInfo(page);
    for (let i = 0; i < TOTAL; i += 1) {
      expect(info.lines[i]).toBe(`L${String(i + 1).padStart(6, "0")}`);
    }
    expect(stats.froms.filter((f) => f !== null).length).toBeGreaterThan(0);
  });

  test("gap triggers a full rejoin: gaps=1, second socket without from, resets=2", async ({
    page,
  }) => {
    const TOTAL = 1000;
    const stats = await installFakeTerminal(page, {
      total: TOTAL,
      seedLines: 300,
      gapAt: 8 * 300 + 200,
    });
    await openTerminal(page);
    await expect
      .poll(async () => (await bufferInfo(page)).gaps, { timeout: 30_000 })
      .toBe("1");
    const info = await bufferInfo(page);
    // The full rejoin lands after the >=250ms reconnect backoff, so poll
    // for it rather than asserting it immediately after the gap.
    await expect
      .poll(async () => (await bufferInfo(page)).resets, { timeout: 30_000 })
      .toBe("2");
    await expect
      .poll(async () => (await bufferInfo(page)).lines.length, { timeout: 30_000 })
      .toBe(TOTAL);
    expect(stats.froms).toContain(null);
  });

  test("reply guards swallow queries; typing x yields exactly one input frame", async ({
    page,
  }) => {
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100, injectQueries: true });
    await openTerminal(page);
    await expect
      .poll(async () => (await bufferInfo(page)).phase, { timeout: 30_000 })
      .toBe("live");
    // The injected query storm arrived; the fake saw ZERO client frames.
    expect(stats.inputs).toEqual([]);
    const view = page.locator("[data-kb-term]");
    await view.click();
    await page.keyboard.type("x");
    await expect.poll(() => stats.inputs.length).toBe(1);
    expect(stats.inputs[0]).toContain('"data":"x"');
  });

  test("keys: Shift+Enter, Enter, Ctrl-C encode to the pinned bytes", async ({ page }) => {
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await openTerminal(page);
    await expect
      .poll(async () => (await bufferInfo(page)).phase, { timeout: 30_000 })
      .toBe("live");
    const area = page.locator(".xterm-helper-textarea");
    await area.press("Shift+Enter");
    // Exactly one input frame (the CSI-u), with no bare-\r double-send:
    // a handler returning true would add a second \r frame.
    await expect.poll(() => stats.inputs.length).toBe(1);
    expect(stats.inputs[0]).toContain("13;2u");
    expect(stats.inputs[0].endsWith('"data":"\\r"}')).toBe(false);
    await area.press("Enter");
    await expect.poll(() => stats.inputs.some((f) => f.endsWith('"data":"\\r"}'))).toBe(true);
    await area.press("Control+c");
    await expect
      .poll(() => stats.inputs.some((f) => f.endsWith('"data":"\\u0003"}')))
      .toBe(true);
  });

  test("hotkeys: typing ? g j / with the terminal focused opens no overlay and all arrive", async ({
    page,
  }) => {
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await openTerminal(page);
    await expect
      .poll(async () => (await bufferInfo(page)).phase, { timeout: 30_000 })
      .toBe("live");
    const view = page.locator("[data-kb-term]");
    await view.click();
    for (const ch of ["?", "g", "j", "/"]) {
      await page.keyboard.type(ch);
    }
    await expect.poll(() => stats.inputs.length).toBeGreaterThanOrEqual(4);
    const joined = stats.inputs.join(" ");
    for (const ch of ["?", "g", "j", "/"]) expect(joined).toContain(`"data":"${ch}"`);
    await expect(page.locator('[role="dialog"]')).toHaveCount(0);
  });

  test("width table: 40 kitty placeholder cells render width 1", async ({ page }) => {
    await installFakeTerminal(page, { total: 40, seedLines: 40, widthTest: true });
    await openTerminal(page);
    await expect
      .poll(async () => (await bufferInfo(page)).width, { timeout: 30_000 })
      .toBe("unicode-graphemes");
    const info = await bufferInfo(page);
    expect(info.cellWidths).toHaveLength(40);
    for (const w of info.cellWidths) expect(w).toBe(1);
  });

  test("exit: caption shows the code and no further tickets arrive", async ({ page }) => {
    const stats = await installFakeTerminal(page, { total: 200, seedLines: 100, exitCode: 3 });
    await openTerminal(page);
    await expect(page.locator('[data-testid="kb-term-caption"]')).toContainText("exited (code 3)", {
      timeout: 30_000,
    });
    const tickets = stats.tickets;
    await page.waitForTimeout(3000);
    expect(stats.tickets).toBe(tickets);
    expect(stats.sockets).toBe(1);
  });

  test("close: socket closes with 1000, no more tickets; reopening mints exactly one", async ({
    page,
  }) => {
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await openTerminal(page);
    await expect
      .poll(async () => (await bufferInfo(page)).phase, { timeout: 30_000 })
      .toBe("live");
    // The panel's own Close disconnects and leaves for the Terminals page; Back is the session it was opened from.
    await page.locator('[data-testid="kb-term-close"]').click();
    await expect(page.locator("[data-kb-term]")).toHaveCount(0);
    await expect(page).toHaveURL(`${BASE}/terminals`);
    await page.goBack();
    await expect(page.locator('[data-testid="continue-in-terminal"]')).toHaveText("Open terminal");
    await expect.poll(() => stats.closes).toContain(1000);
    const tickets = stats.tickets;
    await page.waitForTimeout(1000);
    expect(stats.tickets).toBe(tickets);
    await page.locator('[data-testid="continue-in-terminal"]').click();
    await expect(page.locator("[data-kb-term]")).toBeVisible({ timeout: 15_000 });
    expect(stats.tickets).toBe(tickets + 1);
  });

  test("disabled: ticket 404 shows 'terminal disabled', one attempt, no WS", async ({ page }) => {
    const stats = await installFakeTerminal(page, { total: 100, ticketStatus: 404 });
    await openTerminal(page);
    await expect(page.locator('[data-testid="kb-term-caption"]')).toContainText("terminal disabled", {
      timeout: 15_000,
    });
    expect(stats.tickets).toBe(1);
    expect(stats.sockets).toBe(0);
  });

  test("1012: reconnects after backoff with a fresh ticket and a from", async ({ page }) => {
    const stats = await installFakeTerminal(page, { total: 500, seedLines: 200, restartOnce: true });
    await openTerminal(page);
    await expect.poll(() => stats.sockets).toBeGreaterThanOrEqual(2);
    expect(stats.tickets).toBeGreaterThanOrEqual(2);
    expect(stats.closes).toContain(1012);
    const froms = stats.froms.filter((f) => f !== null) as number[];
    expect(froms.length).toBeGreaterThan(0);
  });

  test("profile pin mismatch: panel is blocked, no seed applied", async ({ page }) => {
    await installFakeTerminal(page, { total: 100, profilePatch: { xterm: "9.9.9" } });
    await openTerminal(page);
    await expect
      .poll(async () => (await bufferInfo(page)).phase, { timeout: 15_000 })
      .toBe("blocked");
    const info = await bufferInfo(page);
    expect(info.resets).toBe("0");
    expect(info.lines).toEqual([]);
  });
  test("second Profile with a new grid recreates the terminal and rejoins full", async ({
    page,
  }) => {
    const stats = await installFakeTerminal(page, {
      total: 300,
      seedLines: 100,
      secondProfile: { cols: 80, rows: 24 },
    });
    await openTerminal(page);
    // The grid caption flips to the new profile's cols x rows (the fake list row still
    // describes 120x40, so it cannot vouch for an owner: the size alone, FUTERMPOLISH W1), and the
    // full rejoin increments resets on the second socket.
    await expect(page.locator('[data-testid="kb-term-grid"]')).toHaveText("80x24", {
      timeout: 30_000,
    });
    await expect
      .poll(async () => (await bufferInfo(page)).resets, { timeout: 30_000 })
      .toBe("2");
    await expect.poll(() => stats.sockets).toBe(2);
    expect(stats.froms[1]).toBeNull();
  });

  test("layout: the host follows the xterm screen and nothing paints over what follows", async ({
    page,
  }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await openTerminal(page);
    await expect
      .poll(async () => (await bufferInfo(page)).phase, { timeout: 30_000 })
      .toBe("live");
    const geo = await page.evaluate(() => {
      const host = document.querySelector("[data-kb-term]") as HTMLElement;
      const screen = host.querySelector(".xterm-screen") as HTMLElement;
      const sec = document.querySelector('[data-testid="term-shell"]') as HTMLElement;
      const next = sec.nextElementSibling as HTMLElement | null;
      return {
        host: host.getBoundingClientRect().height,
        screen: screen.getBoundingClientRect().height,
        secBottom: sec.getBoundingClientRect().bottom,
        screenBottom: screen.getBoundingClientRect().bottom,
        nextTop: next ? next.getBoundingClientRect().top : null,
      };
    });
    expect(geo.host).toBeGreaterThanOrEqual(geo.screen - 1);
    expect(geo.screenBottom).toBeLessThanOrEqual(geo.secBottom + 1);
    if (geo.nextTop !== null) expect(geo.nextTop).toBeGreaterThanOrEqual(geo.screenBottom - 1);
  });

  test("a mid-stream resize marker updates the grid chip, the term and the fit", async ({
    page,
  }) => {
    await installFakeTerminal(page, {
      total: 300,
      seedLines: 100,
      midResize: { cols: 80, rows: 24 },
    });
    await openTerminal(page);
    await expect(page.locator('[data-testid="kb-term-grid"]')).toHaveText("80x24", {
      timeout: 30_000,
    });
    await expect
      .poll(async () => (await bufferInfo(page)).rows, { timeout: 30_000 })
      .toBe(24);
    await expect
      .poll(async () =>
        page.evaluate(() => {
          const host = document.querySelector("[data-kb-term]") as HTMLElement;
          const screen = host.querySelector(".xterm-screen") as HTMLElement;
          return screen.getBoundingClientRect().width <= host.clientWidth + 1;
        }),
      )
      .toBe(true);
  });

  test("narrow host: fit still too wide at fontSize 10 overflows-x auto", async ({
    page,
  }) => {
    // At and below 860 px the panel is the phone view in a Sheet (T17,
    // spa-terminal-phone.spec.ts), so the desktop panel's narrow-host
    // fallback is exercised by narrowing the host itself, not the viewport.
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await openTerminal(page);
    await expect
      .poll(async () => (await bufferInfo(page)).phase, { timeout: 30_000 })
      .toBe("live");
    await page.addStyleTag({ content: "[data-kb-term]{width:300px}" });
    // The ResizeObserver refits (100 ms debounce); 300 px cannot hold 120
    // columns at the 10 px floor, so the host falls back to overflow-x auto.
    await expect
      .poll(
        () =>
          page.evaluate(() => {
            const el = document.querySelector("[data-kb-term]") as HTMLElement | null;
            return el?.style.overflowX ?? "";
          }),
        { timeout: 10_000 },
      )
      .toBe("auto");
  });

  test("opens with the last 2,000 lines; Find on an older line fetches the rest and finds it by itself", async ({ page }) => {
    const TOTAL = 5000;
    // More than all lines, so the seed holds every byte of them (the fake counts 8 a line).
    const stats = await installFakeTerminal(page, { total: TOTAL, seedLines: 2 * TOTAL, shortHistory: true });
    await openTerminal(page);
    await expect.poll(async () => (await bufferInfo(page)).lines.at(-1), { timeout: 30_000 }).toBe("L005000");
    const first = await bufferInfo(page);
    expect([first.lines[0], first.lines.length]).toEqual(["L003001", 2000]);
    expect(stats.histories).toEqual([2000]);

    const icon = page.locator('[data-testid="kb-term-find-toggle"]');
    if (await icon.isVisible()) await icon.click();
    else {
      await page.locator('[data-testid="kb-term-more"]').click();
      await page.locator('.kb-menu__surface [data-testid="kb-term-more-find"]').click();
    }
    await page.locator('[data-testid="kb-term-find-input"]').fill("L000100");
    await page.keyboard.press("Enter");
    await expect(page.locator('[data-testid="kb-term-find-note"]')).toHaveText("1 matches", { timeout: 30_000 });
    const all = await bufferInfo(page);
    expect([all.lines[0], all.lines.length, all.gaps]).toEqual(["L000001", TOTAL, "0"]);
    expect(stats.histories).toEqual([2000, null]);
    expect(stats.froms).toEqual([null, null]);
    // The found line is on screen, selected.
    expect(
      await page.evaluate(() => (document.querySelector("[data-kb-term]") as unknown as { __kbTerm: { getSelection(): string } }).__kbTerm.getSelection()),
    ).toBe("L000100");
  });

  test("F6 goes from the terminal to its title bar and back; closing Find gives the keyboard back to the terminal after a mouse press, else to the control that opened it", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await openTerminal(page);
    await expect.poll(async () => (await bufferInfo(page)).phase, { timeout: 30_000 }).toBe("live");
    const input = page.locator(".xterm-helper-textarea");
    const inBar = (): Promise<boolean> => page.evaluate(() => document.activeElement?.closest('[data-testid="kb-term-bar"]') !== null);
    // The terminal takes Tab and Esc for the program: F6 is the way out of it, and the way back.
    await input.focus();
    await page.keyboard.press("F6");
    await expect.poll(inBar).toBe(true);
    await page.keyboard.press("F6");
    await expect(input).toBeFocused();

    // Find by the mouse: the press leaves the keyboard in the terminal, and closing Find gives it back there.
    const icon = page.locator('[data-testid="kb-term-find-toggle"]');
    const opener = (await icon.isVisible()) ? icon : page.locator('[data-testid="kb-term-more"]');
    if (opener === icon) await icon.click();
    else {
      await opener.click();
      await page.locator('.kb-menu__surface [data-testid="kb-term-more-find"]').click();
    }
    await expect(page.locator('[data-testid="kb-term-find-input"]')).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page.locator('[data-testid="kb-term-find-input"]')).toHaveCount(0);
    await expect(input).toBeFocused();

    // By the keyboard: Esc closes it and the keyboard is on the control that opened it.
    await page.keyboard.press("F6");
    await opener.focus();
    await page.keyboard.press("Enter");
    if (opener !== icon) await page.locator('.kb-menu__surface [data-testid="kb-term-more-find"]').press("Enter");
    await expect(page.locator('[data-testid="kb-term-find-input"]')).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page.locator('[data-testid="kb-term-find-input"]')).toHaveCount(0);
    await expect(opener).toBeFocused();
    await expect(input).not.toBeFocused();
  });
});

// FUMINLIST — a live-only session page (the registry has heard from the
// session, no capture yet) becomes the full page by itself when the capture
// lands: the real `session.captured` SSE event drives it, with no reload and
// no hand-made cache invalidation. Everything is synthetic.
test.describe("FUMINLIST — live-only card to full card on a real capture", () => {
  test("the pending caption goes away and the capture-backed sections appear", async ({
    page,
    request,
  }) => {
    const sid = `e2e-fuminlist-${Date.now()}`;
    const at = new Date().toISOString().replace(/\.\d+Z$/, "Z");
    const beat = await request.post(`${BASE}/api/sessions/beat`, {
      data: { v: 1, session_id: sid, harness: "claude", event: "start", at, cwd: "/work/e2e-fuminlist" },
    });
    expect(beat.status()).toBe(200);

    await page.goto(`${BASE}/sessions/${sid}`);
    await expect(page.getByTestId("session-capture-pending")).toBeVisible({ timeout: 20_000 });
    await expect(page.getByTestId("session-sec-outcome")).toHaveCount(0);

    const lines = [
      `{"type":"user","timestamp":"2026-07-01T09:00:00Z","cwd":"/work/e2e-fuminlist","gitBranch":"main","promptSource":"typed","message":{"role":"user","content":"synthetic prompt"}}`,
      `{"type":"assistant","timestamp":"2026-07-01T09:05:00Z","message":{"role":"assistant","content":[{"type":"text","text":"synthetic closing"}]}}`,
    ];
    const seed = await request.post(`${BASE}/api/kb/mem/artifacts`, {
      data: {
        title: `Session transcript 20260701T0900${sid.slice(-4)}Z`,
        body_html: `<pre>${lines.join("\n")}</pre>`,
        category: "memory-session",
        session_id: sid,
      },
    });
    expect(seed.ok()).toBeTruthy();

    // No reload and no invalidation from the test: only the SSE bridge.
    await expect(page.getByTestId("session-sec-outcome")).toBeVisible({ timeout: 30_000 });
    await expect(page.getByTestId("session-capture-pending")).toHaveCount(0);

    await request.post(`${BASE}/api/sessions/beat`, {
      data: { v: 1, session_id: sid, harness: "claude", event: "end", at, cwd: "/work/e2e-fuminlist" },
    });
  });
});

test.describe("BANSI — theme-derived ANSI palette", () => {
  test("the xterm theme carries a token-derived ANSI 16 and follows a theme switch", async ({ page }) => {
    await installFakeTerminal(page, { total: 50, seedLines: 50 });
    await openTerminal(page);
    // `[data-kb-term]` is visible as soon as the panel mounts; `__kbTerm` is assigned by a later
    // effect, once the lazily imported xterm chunk has created the terminal. Wait for that seam.
    await page.waitForFunction(
      () => !!(document.querySelector("[data-kb-term]") as unknown as { __kbTerm?: unknown } | null)?.__kbTerm,
      undefined,
      { timeout: 15_000 },
    );
    type Snap = { mcr: unknown; theme: Record<string, string> };
    const snap = (): Promise<Snap> =>
      page.evaluate(() => {
        const el = document.querySelector("[data-kb-term]") as unknown as {
          __kbTerm: { options: { minimumContrastRatio: unknown; theme: Record<string, string> } };
        };
        const o = el.__kbTerm.options;
        return { mcr: o.minimumContrastRatio, theme: { ...o.theme } };
      });
    const before = await snap();
    expect(before.mcr).toBe(4.5);
    expect(before.theme.red).toMatch(/^#[0-9a-f]{6}$/);
    expect(before.theme.brightWhite).toMatch(/^#[0-9a-f]{6}$/);

    await page.evaluate(() => {
      const root = document.documentElement;
      root.setAttribute("data-theme", "light");
      root.setAttribute("data-kbc-theme", "flexoki-light");
      window.dispatchEvent(new Event("kb:theme-applied"));
    });
    await expect
      .poll(async () => (await snap()).theme.background, { timeout: 10_000 })
      .not.toBe(before.theme.background);
    const after = await snap();
    expect(after.theme.red).toMatch(/^#[0-9a-f]{6}$/);
    expect(after.theme.red).not.toBe(before.theme.red);
    expect(after.theme.brightWhite).not.toBe(before.theme.brightWhite);
  });
});
