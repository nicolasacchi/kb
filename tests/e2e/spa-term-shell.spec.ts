import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { SETTLE, boxesOf } from "./fixtures/boxes";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { strayStops, tabStops, takesFocus } from "./fixtures/tab-walk";
import { awaitFitSettled } from "./fixtures/term-fit";
import { pressTermMoreRow } from "./fixtures/term-more";

// BSHELL — the terminal's own page (/terminals/:id; /term/:id redirects): the Terminals list and the
// session page both lead to it, the legacy `?term=` link redirects to it, and
// the rail's collapsed flag survives a reload. TERMUI: the right rail has three
// modes (open, a 44 px mini strip, closed) and the title bar says the run state
// in a word and leads with the terminal's automatic name. CHROMIUM desktop only (the
// phone layer is in spa-terminal-phone.spec.ts). Transport is the fake tap.

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

const VIEW = "[data-kb-term]";
const RAIL_TABS = ["now", "conversation", "agents", "changes", "files", "knowledge"] as const;

/** One synthetic live-status row for the fixture terminal (bound by session id, named by `term`). */
async function mockLive(page: Page, extra: Record<string, unknown> = {}): Promise<void> {
  await page.route("**/api/sessions/live-status", (r) =>
    r.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        sessions: [
          {
            session_id: SID,
            harness: "omp",
            holder: "agent",
            state: "working",
            source: "hook",
            confidence: "observed",
            since_unix: 1760000000,
            since_secs: 10,
            resume: "",
            blocked: false,
            term: TERM_ID,
            ...extra,
          },
        ],
      }),
    }),
  );
}

const stored = (page: Page, key: string): Promise<string | null> => page.evaluate((k) => window.localStorage.getItem(k), key);

async function expectLive(page: Page): Promise<void> {
  await expect(page.locator(VIEW)).toBeVisible({ timeout: 15_000 });
  await expect(page.locator(VIEW)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
}

test.describe("BSHELL /terminals/:id", () => {
  test("(a) a /terminals hub row lands on /terminals/<id> with the shell and a live viewport", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.goto(`${BASE}/terminals`);
    const row = page.locator(`[data-testid="hub-row"][data-term="${TERM_ID}"]`);
    await expect(row).toBeVisible({ timeout: 20_000 });
    await row.click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await expect(page.locator('[data-testid="term-shell"]')).toBeVisible();
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-kb-term-layout", "desktop");
    await expectLive(page);
  });

  test("(b) the legacy /sessions?term=<id> link lands on /terminals/<id>", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.goto(`${BASE}/sessions?term=${TERM_ID}`);
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await expect(page.locator('[data-testid="term-shell"]')).toBeVisible();
    await expectLive(page);
  });

  test("(c) the session page's Open terminal link navigates to the terminal page and mounts no inline panel", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.goto(`${BASE}/sessions/${SID}`);
    await expect(page.locator('[data-testid="continue-in-terminal"]')).toBeVisible({ timeout: 15_000 });
    await expect(page.locator(VIEW)).toHaveCount(0);
    await page.locator('[data-testid="continue-in-terminal"]').click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
    await expectLive(page);
  });

  test("(d) the rail collapses with the toggle and stays collapsed after a reload", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    const toggle = page.locator('[data-testid="term-rail-toggle"]');
    await expect(toggle).toHaveAttribute("aria-expanded", "true", { timeout: 15_000 });
    await expect(page.locator('[data-testid="conv-rail"]')).toBeVisible();
    await toggle.click();
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(page.locator('[data-testid="conv-rail"]')).toHaveCount(0);
    await page.reload();
    await expect(page.locator('[data-testid="term-rail-toggle"]')).toHaveAttribute("aria-expanded", "false", {
      timeout: 15_000,
    });
    await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-rail", "closed");
  });

  // TERMUI: three modes on `term-shell[data-rail]`. Shrink keeps a 44 px strip that still informs and mounts
  // no tab body; a tab icon brings the full rail back on that tab; Hide closes it; the title-bar toggle
  // returns to the LAST visible mode.
  test("(e) Shrink panels -> the mini strip; a tab icon -> open on that tab; Hide -> closed; the toggle returns to the strip", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await mockLive(page, {
      status: { model: "opus-synth", context_pct: 42, cost_usd: 1.5 },
      background: { agent: 1, shell: 1, other: 0 },
    });
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expectLive(page);
    const shell = page.locator('[data-testid="term-shell"]');
    const toggle = page.locator('[data-testid="term-rail-toggle"]');
    const mini = page.locator('[data-testid="term-rail-mini"]');
    const shrink = page.locator('[data-testid="term-rail-shrink"]');
    const pane = page.locator(".kb-termshell__pane");
    const paneWidth = async (): Promise<number> => (await pane.boundingBox())!.width;
    await expect(shell).toHaveAttribute("data-rail", "open");
    await expect(mini).toHaveCount(0);
    const openWidth = await paneWidth();

    // Shrink is a control beside the tablist, never a ninth tab.
    await expect(shrink).toHaveAttribute("aria-label", "Shrink panels");
    await expect(page.locator('.kb-panel__strip > [role="tablist"]')).toHaveCount(1);
    await expect(page.locator('[role="tablist"] [data-testid="term-rail-shrink"]')).toHaveCount(0);
    await expect(page.getByRole("tablist").getByRole("tab")).toHaveCount(RAIL_TABS.length);
    await shrink.click();
    await expect(shell).toHaveAttribute("data-rail", "mini");
    await expect(mini).toBeVisible();
    expect(Math.abs((await mini.boundingBox())!.width - 44), "the strip is 44 px wide").toBeLessThanOrEqual(1);
    // No tab body is mounted in the strip (tab bodies fetch).
    await expect(page.getByRole("tabpanel")).toHaveCount(0);
    await expect(page.getByRole("tablist")).toHaveCount(0);
    await expect(page.locator('[data-testid="conv-rail"]')).toHaveCount(0);
    // The strip is the rail the toggle names: still shown, and focus moved to the control that undoes Shrink.
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await expect(toggle).toHaveAttribute("aria-label", "Hide panels");
    expect(await toggle.getAttribute("aria-controls")).toBe(await mini.getAttribute("id"));
    await expect(page.locator('[data-testid="term-rail-expand"]')).toBeFocused();
    expect(await stored(page, "kb-term-rail-mini")).toBe("1");
    expect(await stored(page, "kb-term-rail-open")).toBe("1");
    // What the strip says about this terminal: state in a word, context, cost, background work.
    const state = page.locator('[data-testid="mini-state"]');
    await expect(state).toHaveAttribute("data-run", "working", { timeout: 25_000 });
    await expect(state).toContainText("working");
    await expect(page.locator('[data-testid="mini-context"]')).toContainText("42");
    await expect(page.locator('[data-testid="mini-cost"]')).toHaveText("$1.50");
    await expect(page.locator('[data-testid="mini-cost"]')).toHaveAttribute("aria-label", "Cost $1.50");
    await expect(page.locator('[data-testid="mini-background"]')).toHaveAttribute("aria-label", "2 background tasks");
    for (const t of RAIL_TABS) await expect(page.locator(`[data-testid="mini-tab-${t}"]`)).toBeVisible();
    await expect(page.locator('[data-testid="mini-tab-changes"]')).toHaveAttribute("aria-label", "Open Changes");
    // The pane takes the room the rail gave up.
    await expect.poll(paneWidth).toBeGreaterThan(openWidth);
    const miniWidth = await paneWidth();

    // A tab icon: the full rail again, on that tab, focus on it.
    await page.locator('[data-testid="mini-tab-changes"]').click();
    await expect(shell).toHaveAttribute("data-rail", "open");
    await expect(mini).toHaveCount(0);
    const changes = page.locator('[data-testid="term-tab-changes"]');
    await expect(changes).toHaveAttribute("aria-selected", "true");
    await expect(changes).toBeFocused();
    await expect(page.getByRole("tabpanel")).toHaveAttribute("aria-labelledby", (await changes.getAttribute("id")) ?? "");
    expect(await stored(page, "kb-term-rail-mini")).toBe("0");
    expect(await stored(page, "kb-term-rail-tab")).toBe("changes");
    await expect.poll(async () => Math.abs((await paneWidth()) - openWidth), { message: "the pane is back at its open-rail width" }).toBeLessThanOrEqual(0.5);

    // Shrink again, then Hide: closed, focus on the toggle that brings it back.
    await shrink.click();
    await expect(mini).toBeVisible();
    await page.locator('[data-testid="term-rail-hide"]').click();
    await expect(shell).toHaveAttribute("data-rail", "closed");
    await expect(mini).toHaveCount(0);
    await expect(page.locator(".kb-termshell__rail")).toBeHidden();
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(toggle).toHaveAttribute("aria-label", "Show panels");
    await expect(toggle).toBeFocused();
    expect(await stored(page, "kb-term-rail-open")).toBe("0");
    expect(await stored(page, "kb-term-rail-mini")).toBe("1");
    await expect.poll(paneWidth).toBeGreaterThan(miniWidth);

    // The toggle returns to the last visible mode (the strip), and that survives a reload.
    await toggle.click();
    await expect(shell).toHaveAttribute("data-rail", "mini");
    await expect(mini).toBeVisible();
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await page.reload();
    await expect(shell).toHaveAttribute("data-rail", "mini", { timeout: 15_000 });
    await expect(mini).toBeVisible();
    await expect(page.getByRole("tabpanel")).toHaveCount(0);

    // Expand: the full rail on the tab it had, focus on Shrink.
    await page.locator('[data-testid="term-rail-expand"]').click();
    await expect(shell).toHaveAttribute("data-rail", "open");
    await expect(changes).toHaveAttribute("aria-selected", "true");
    await expect(shrink).toBeFocused();
    expect(await stored(page, "kb-term-rail-mini")).toBe("0");
  });

  test("(f) a stored kb-term-rail-open choice still decides open or closed when no mini choice is stored", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.addInitScript(() => {
      if (window.localStorage.getItem("kb-term-rail-open") === null) window.localStorage.setItem("kb-term-rail-open", "0");
    });
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    const shell = page.locator('[data-testid="term-shell"]');
    const toggle = page.locator('[data-testid="term-rail-toggle"]');
    await expect(shell).toHaveAttribute("data-rail", "closed", { timeout: 15_000 });
    await expect(page.locator('[data-testid="term-rail-mini"]')).toHaveCount(0);
    await toggle.click();
    await expect(shell).toHaveAttribute("data-rail", "open");
    await expect(page.locator('[data-testid="conv-rail"]')).toBeVisible();
    expect(await stored(page, "kb-term-rail-mini")).toBeNull();
  });

  // Chromium starts the first Tab from the last element `scrollIntoView` was called on, even when nothing had to
  // scroll: neither the panel nor the panels' tabs may use it while the page opens.
  for (const panels of ["open", "hidden"] as const) {
    test(`(g) the first Tab on a freshly opened terminal page reaches the skip link, panels ${panels}`, async ({ page }) => {
      await page.addInitScript((v) => window.localStorage.setItem("kb-term-rail-open", v), panels === "open" ? "1" : "0");
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await admit(page);
      await page.goto(`${BASE}/terminals/${TERM_ID}`);
      await expectLive(page);
      await awaitFitSettled(page);
      await expect(page.locator('[data-testid="term-shell"]')).toHaveAttribute("data-rail", panels === "open" ? "open" : "closed");
      expect(await page.evaluate(() => document.activeElement === document.body), "opening a terminal takes no focus").toBe(true);
      await page.keyboard.press("Tab");
      await expect(page.locator("a.skip-link")).toBeFocused();
    });
  }

  test("(h) the maximised terminal keeps Tab and Shift+Tab in its panel and the page behind takes no focus; leaving it gives the page back", async ({ page }) => {
    // Without Keyboard Lock the page never asks for the browser's full screen: the pane covers it by CSS.
    await page.addInitScript(() => {
      Object.defineProperty(navigator, "keyboard", { value: undefined, configurable: true });
      window.localStorage.setItem("kb-term-switch-open", "1");
    });
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 300, drive: true, followTakes: true });
    await admit(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expectLive(page);
    await awaitFitSettled(page);
    const PANEL = '[data-testid="kb-terminal"]';
    const list = page.locator('[data-testid="hub-switcher"] [data-switch-row]').first();
    await expect(list).toBeVisible();
    expect(await takesFocus(list)).toBe(true);

    await pressTermMoreRow(page, "kb-term-more-fullscreen");
    await expect(page.locator(`[data-kb-cover] > ${PANEL}`)).toHaveCount(1);
    expect(await page.evaluate(() => document.fullscreenElement === null)).toBe(true);
    await expect.poll(() => takesFocus(list), { message: "the page behind the terminal takes no focus" }).toBe(false);
    // The grid is fitted to the new box by one take; the terminal is scrolled only once it has followed.
    const taken = (): { cols: number; rows: number } | undefined => stats.drive.find((c: { op: string }) => c.op === "take-size")?.json;
    await expect.poll(taken).toBeTruthy();
    await expect(page.locator('[data-testid="kb-term-grid"]')).toContainText(`${taken()!.cols}x${taken()!.rows}`);
    await awaitFitSettled(page);

    // Back from the panel's first stop (F6 leaves the terminal for it).
    const input = page.locator(`${VIEW} .xterm-helper-textarea`);
    await input.focus();
    await page.keyboard.press("F6");
    await expect(page.locator('[data-testid="kb-term-bar"] :focus')).toHaveCount(1);
    expect(strayStops(await tabStops(page, PANEL, "Shift+Tab", 6))).toEqual([]);
    // And on from its last one: Jump to latest, which stands after the terminal while that is scrolled up.
    await input.focus();
    await page.keyboard.press("Shift+PageUp");
    const jump = page.locator('[data-testid="kb-term-jump"]');
    await expect(jump).toBeVisible();
    await jump.focus();
    await expect(jump).toBeFocused();
    expect(strayStops(await tabStops(page, PANEL, "Tab", 6))).toEqual([]);

    await page.locator('[data-testid="kb-term-fullscreen"]').click();
    await expect(page.locator(`[data-kb-cover] > ${PANEL}`)).toHaveCount(0);
    await expect.poll(() => takesFocus(list)).toBe(true);
  });

  // Only the panel scrolls. A visually hidden element of a tab body is absolute: laid out from outside the
  // panel it stands below the window, the page itself scrolls, and opening the terminal scrolls the banner
  // under the app bar.
  test("(i) a Now tab taller than the window leaves the page still, and the banner's button can be pressed", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 520 });
    await page.addInitScript(() => window.localStorage.setItem("kb-term-rail-tab", "now"));
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await mockLive(page, {
      blocked: true,
      blocked_tool: "Bash",
      detail_reason: "Synthetic permission needed",
      status: { model: "opus-synth", context_pct: 42, cost_usd: 1.5, branch: "synthetic/branch" },
    });
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expectLive(page);
    const show = page.locator('[data-testid="needs-you-go"]');
    await expect(show).toBeVisible({ timeout: 25_000 });
    const panel = page.getByRole("tabpanel");
    await expect(panel.locator('[data-testid="now-sec-stats"]')).toBeAttached({ timeout: 25_000 });
    await awaitFitSettled(page);
    // Such an element, at the very end of the tab (other tabs have their own).
    await panel.evaluate((el) => {
      const probe = document.createElement("span");
      probe.id = "hidden-probe";
      probe.style.cssText = "position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)";
      el.querySelector('[data-testid="now-sec-stats"]')!.append(probe);
    });
    // The case is real: the tab is taller than the panel, and a hidden element belongs below the panel's lower edge.
    const below = await panel.evaluate((el) => {
      el.scrollTop = 0;
      const last = el.querySelector("#hidden-probe")!.parentElement!;
      return last.getBoundingClientRect().top - el.getBoundingClientRect().bottom;
    });
    expect(below, "how far below the panel the last hidden element's line is").toBeGreaterThan(0);

    const view = page.locator(".view");
    await expect
      .poll(() => view.evaluate((v) => ({ scrolled: v.scrollTop, room: v.scrollHeight - v.clientHeight })), { message: "the page has nothing to scroll" })
      .toEqual({ scrolled: 0, room: 0 });
    const atShow = await show.evaluate((el) => {
      const r = el.getBoundingClientRect();
      const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
      return hit !== null && el.contains(hit) ? "the button" : `${hit?.tagName}.${hit?.getAttribute("class")}`;
    });
    expect(atShow, "what is at the middle of the banner's button").toBe("the button");
  });

  test("an unknown terminal id shows the not-found card with a way back", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.goto(`${BASE}/term/zzz`);
    await expect(page.locator('[data-testid="term-not-found"]')).toBeVisible({ timeout: 15_000 });
    await expect(page.locator('[data-testid="term-not-found"] a')).toHaveAttribute("href", "/sessions");
  });
});

test.describe("BHEAD terminal header", () => {
  const STATUS = { model: "opus-synth", context_pct: 42, branch: "feat/synthetic" };

  async function route(page: Page, withStatus: () => boolean): Promise<void> {
    await page.route("**/api/sessions/live-status", (r) =>
      r.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          sessions: [
            {
              session_id: SID,
              harness: "omp",
              holder: "agent",
              state: "working",
              source: "hook",
              confidence: "observed",
              since_unix: 1760000000,
              since_secs: 10,
              resume: "",
              blocked: false,
              term: TERM_ID,
              ...(withStatus() ? { status: STATUS } : {}),
            },
          ],
        }),
      }),
    );
  }

  test("chips appear without changing the header height; verbs stay inside the bar", async ({ page }) => {
    let on = false;
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await route(page, () => on);
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expectLive(page);
    const bar = page.locator('[data-testid="kb-term-bar"]');
    await expect(bar).toBeVisible();
    const state = page.locator('[data-testid="kb-term-state"]');
    await expect(state).toHaveAttribute("data-phase", "live");
    // TERMUI: the state says its word in a tinted pill (it was a bare mark for everything but needs you / ended).
    await expect(state).toHaveText("working", { timeout: 25_000 });
    await expect(state).toHaveAttribute("data-mark", "working");
    await expect(state).toHaveClass(/kb-term__state--pill/);
    // No automatic name is known for this terminal: the bar leads with harness and project, as does the tab title.
    await expect(page.locator('[data-testid="kb-term-name"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="kb-term-harness"]')).toHaveText("omp");
    await expect(page).toHaveTitle("omp · synthetic — terminal");
    await expect(page.locator('[data-testid="kb-term-status-chips"]')).toHaveCount(0);
    const before = (await bar.boundingBox())!;
    on = true;
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await expect(page.locator('[data-testid="kb-term-status-chips"]')).toContainText("ctx 42%", { timeout: 25_000 });
    await expect(page.locator('[data-testid="kb-term-status-chips"]')).toContainText("opus-synth");
    await expect(async () => {
      const { bar: after, close } = await boxesOf(page, { bar: '[data-testid="kb-term-bar"]', close: '[data-testid="kb-term-close"]' });
      expect(after.height).toBe(before.height);
      expect(close.x).toBeGreaterThanOrEqual(after.x);
      expect(close.x + close.width).toBeLessThanOrEqual(after.x + after.width + 1);
      expect(close.y).toBeGreaterThanOrEqual(after.y - 1);
      expect(close.y + close.height).toBeLessThanOrEqual(after.y + after.height + 1);
    }).toPass(SETTLE);
  });

  // TERMUI: the narrowest desktop pane is the one between the terminals list (left) and the panels (right).
  // The bar folds its icons into More in two tiers and squeezes its text, so what it still shows, and always
  // More and Close, lies inside its own box: nothing is painted past its right edge, under the panels.
  // The fixture is the hard case: a session name (the widest text a bar leads with), three status chips, a
  // grid the web owns (Release grid is on offer) and a grid that does not match the window (Fit asks for
  // attention, which holds it in the bar the longest). With a name, Panels folds too at the narrow end.
  test("list and panels open: from 1130 down to 862 px every control the bar shows is inside it and can be pressed; folded Terminals and Panels work from More", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100, gridOwner: "kb-term" });
    await mockLive(page, { name: "Synthetic parser refactor", name_source: "native", status: STATUS });
    await admit(page);
    await page.addInitScript(() => {
      if (window.localStorage.getItem("kb-term-switch-open") === null) window.localStorage.setItem("kb-term-switch-open", "1");
    });
    // This narrow both sides are shown shrunk. Opened by a click they stay open at every width from here up.
    await page.setViewportSize({ width: 862, height: 720 });
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expectLive(page);
    const shell = page.locator('[data-testid="term-shell"]');
    const bar = page.locator('[data-testid="kb-term-bar"]');
    await page.locator('[data-testid="term-rail-expand"]').click();
    const frame = page.locator('[data-testid="hub-frame"]');
    await expect(frame).toHaveAttribute("data-level", "1");
    // Small, medium, large.
    await page.locator('[data-testid="hub-switch-toggle"]').click();
    await page.locator('[data-testid="hub-switch-toggle"]').click();
    await expect(frame).toHaveAttribute("data-level", "6");
    await expect(shell).toHaveAttribute("data-rail", "open");
    await expect(page.locator('[data-testid="kb-term-name"]')).toHaveText("Synthetic parser refactor", { timeout: 25_000 });
    await expect(page.locator('[data-testid="kb-term-status-chips"]')).toContainText("ctx 42%");

    /** "ok", or what is wrong with the bar right now (a condition to poll: the fold is measured after a resize). */
    const barState = (): Promise<string> =>
      bar.evaluate((el) => {
        const box = el.getBoundingClientRect();
        const drawn = (e: Element): boolean => {
          const r = e.getBoundingClientRect();
          return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== "hidden";
        };
        const name = (e: Element): string => e.getAttribute("data-testid") ?? e.getAttribute("class") ?? e.tagName.toLowerCase();
        const pick = '[data-testid="kb-term-tools"] button, [data-testid="kb-term-more"], [data-testid="kb-term-close"]';
        const controls = [...new Set(el.querySelectorAll(pick))].filter(drawn);
        const wrong: string[] = [];
        if (el.scrollWidth !== el.clientWidth) wrong.push(`the bar scrolls: scrollWidth ${el.scrollWidth}, clientWidth ${el.clientWidth}`);
        if (Math.abs(box.height - 28) > 0.5) wrong.push(`the bar is ${box.height} px high`);
        for (const c of controls) {
          const r = c.getBoundingClientRect();
          if (r.right > box.right + 0.5 || r.left < box.left - 0.5) wrong.push(`${name(c)} ${Math.round(r.left - box.left)}..${Math.round(r.right - box.left)} outside the ${Math.round(box.width)} px bar`);
        }
        for (const id of ["kb-term-more", "kb-term-close"]) {
          const b = controls.find((c) => c.getAttribute("data-testid") === id);
          if (!b) {
            wrong.push(`${id} is not drawn`);
            continue;
          }
          const r = b.getBoundingClientRect();
          const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
          if (!hit || !b.contains(hit)) wrong.push(`${id} is covered by ${hit ? name(hit) : "nothing"}`);
        }
        return wrong.length === 0 ? "ok" : `fold=${el.getAttribute("data-fold")} squeeze=${el.getAttribute("data-squeeze")}: ${wrong.join("; ")}`;
      });

    for (const width of [1130, 1000, 960, 920, 880, 862]) {
      await page.setViewportSize({ width, height: 720 });
      await expect.poll(barState, { message: `the title bar at ${width} px`, timeout: 10_000 }).toBe("ok");
      // Not a passing moment between two measurements: still right a few frames later.
      await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
      expect(await barState(), `the title bar at ${width} px, settled`).toBe("ok");
    }

    // At 862 the switcher and the panels toggle are folded: More names both, and each does its job.
    const folded = ((await bar.getAttribute("data-fold")) ?? "").split(" ");
    expect(folded, "Terminals and Panels are folded at 862").toEqual(expect.arrayContaining(["terminals", "panels"]));
    await expect(page.locator('[data-testid="term-rail-toggle"]')).toHaveCount(0);
    const more = page.locator('[data-testid="kb-term-more"]');
    const menu = page.locator(".kb-menu__surface");
    await more.click();
    await expect(menu.locator('[data-testid="kb-term-more-terminals"]')).toContainText("Terminals");
    await expect(menu.locator('[data-testid="kb-term-more-panels"]')).toHaveText("Hide panels");
    await menu.locator('[data-testid="kb-term-more-terminals"]').click();
    const pop = page.locator('[data-testid="kb-term-switcher-pop"]');
    await expect(pop).toBeVisible();
    await expect(page.locator('[data-testid="kb-term-switcher-row"]')).toHaveCount(1);
    const pb = (await pop.boundingBox())!;
    expect(pb.x, "the switcher popover's left edge").toBeGreaterThanOrEqual(0);
    expect(pb.y, "the switcher popover's top edge").toBeGreaterThanOrEqual(0);
    expect(pb.x + pb.width, "the switcher popover's right edge").toBeLessThanOrEqual(862);
    expect(pb.y + pb.height, "the switcher popover's bottom edge").toBeLessThanOrEqual(720);
    await page.keyboard.press("Escape");
    await expect(pop).toHaveCount(0);

    await more.click();
    await menu.locator('[data-testid="kb-term-more-panels"]').click();
    await expect(shell).toHaveAttribute("data-rail", "closed");
    await expect(page.locator(".kb-termshell__rail")).toBeHidden();
    // The pane took the panels' room: the toggle is back in the bar, and the bar is still whole.
    await expect(page.locator('[data-testid="term-rail-toggle"]')).toHaveAttribute("aria-label", "Show panels");
    await expect.poll(barState, { message: "the title bar at 862 px with the panels hidden" }).toBe("ok");
  });

  test("a live idle terminal reads idle; the harness's session name leads the bar and the tab title", async ({ page }) => {
    const NAME = "Synthetic parser refactor";
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await mockLive(page, { state: "waiting", name: NAME, name_source: "native" });
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expectLive(page);
    const bar = page.locator('[data-testid="kb-term-bar"]');
    const state = bar.locator('[data-testid="kb-term-state"]');
    await expect(state).toHaveAttribute("data-phase", "live");
    await expect(state).toHaveAttribute("data-mark", "idle");
    await expect(state).toHaveText("idle");
    // The word is the state's name: the mark beside it is not announced a second time.
    await expect(state.getByRole("img")).toHaveCount(0);
    await expect(state.locator('[role="img"][data-state="idle"]')).toHaveCount(1);
    await expect(bar.locator('[data-testid="kb-term-caption"]')).toHaveCount(0);

    const name = bar.locator('[data-testid="kb-term-name"]');
    await expect(name).toHaveText(NAME, { timeout: 25_000 });
    const harness = bar.locator('[data-testid="kb-term-harness"]');
    await expect(harness).toHaveText("omp");
    await expect(bar.locator('[data-testid="kb-term-project"]')).toHaveText("synthetic");
    await expect(async () => {
      const box = await boxesOf(page, {
        bar: '[data-testid="kb-term-bar"]',
        name: '[data-testid="kb-term-bar"] [data-testid="kb-term-name"]',
        harness: '[data-testid="kb-term-bar"] [data-testid="kb-term-harness"]',
        state: '[data-testid="kb-term-bar"] [data-testid="kb-term-state"]',
      });
      expect(box.name.x + box.name.width, "the name leads, the harness/project heading follows").toBeLessThanOrEqual(box.harness.x + 0.5);
      expect(box.harness.x + box.harness.width, "the state pill follows the heading").toBeLessThanOrEqual(box.state.x + 0.5);
      // Still ONE row of control height: name, heading and pill share the bar's line.
      for (const what of ["name", "harness", "state"] as const) {
        const b = box[what];
        expect(b.y, `${what} top inside the bar`).toBeGreaterThanOrEqual(box.bar.y - 0.5);
        expect(b.y + b.height, `${what} bottom inside the bar`).toBeLessThanOrEqual(box.bar.y + box.bar.height + 0.5);
      }
    }).toPass(SETTLE);
    await expect(page).toHaveTitle(`${NAME} · omp — terminal`);
  });

  test("the program's own terminal title names the terminal: once in the bar, remembered for the hub", async ({ page }) => {
    const TITLE = "Synthetic task title";
    // OSC 0 after the numbered lines: the program sets its terminal title.
    await installFakeTerminal(page, { total: 300, seedLines: 100, tailText: `\u001b]0;${TITLE}\u0007` });
    await mockLive(page);
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expectLive(page);
    const bar = page.locator('[data-testid="kb-term-bar"]');
    await expect(bar.locator('[data-testid="kb-term-name"]')).toHaveText(TITLE, { timeout: 25_000 });
    // The program title says the same as the name: it is not drawn a second time.
    await expect(bar.locator('[data-testid="kb-term-title"]')).toHaveCount(0);
    expect((await bar.innerText()).split(TITLE).length - 1, "the title appears once in the bar").toBe(1);
    await expect(page).toHaveTitle(`${TITLE} · omp — terminal`);
    // Remembered in this browser, so the Terminals page names the row by it without opening the terminal.
    expect(await stored(page, "kb-term-names")).toContain(TITLE);
    await page.goto(`${BASE}/terminals`);
    const row = page.locator(`[data-testid="hub-row"][data-term="${TERM_ID}"]`);
    await expect(row.locator(".kb-hub__name")).toHaveText(TITLE, { timeout: 20_000 });
  });

  test.describe("phone chrome", () => {
    test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

    test("every header button is at least 40px and the state dot is in the bar", async ({ page }) => {
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await route(page, () => true);
      await admit(page);
      await page.goto(`${BASE}/term/${TERM_ID}`);
      const vp = page.locator("[data-kb-term-viewport]");
      await expect(vp).toBeVisible({ timeout: 15_000 });
      await expect(vp).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
      const bar = page.locator(".kb-term-phone__bar");
      await expect(bar).toBeVisible({ timeout: 15_000 });
      await expect(bar.locator('[data-testid="kb-term-state"]')).toHaveAttribute("data-phase", "live");
      const buttons = bar.locator("button");
      const n = await buttons.count();
      expect(n).toBeGreaterThan(0);
      for (let i = 0; i < n; i += 1) {
        const box = (await buttons.nth(i).boundingBox())!;
        expect(box.height).toBeGreaterThanOrEqual(40);
        expect(box.width).toBeGreaterThanOrEqual(40);
      }
      // PHUI-TERM: the model sits on the name block's second line; the typed chips (ctx, ...) are in the
      // status line a tap on the name block shows.
      await expect(page.locator('[data-testid="kb-term-phone-line"]')).toContainText("opus-synth", { timeout: 25_000 });
      await bar.locator('[data-testid="kb-term-phone-name"]').click();
      await expect(page.locator('[data-testid="kb-term-phone-status"] [data-testid="kb-term-status-chips"]')).toContainText("ctx 42%");
    });
  });
});

test.describe("BSTATE terminal state overlays", () => {
  test("reconnecting shows a card over an unchanged pane box, announces politely and clears on recovery", async ({ page }) => {
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expectLive(page);
    const view = page.locator(VIEW);
    const announce = page.locator('[data-testid="kb-term-announce"]');
    await expect(page.locator('[data-testid="kb-term-overlay"]')).toHaveCount(0);
    await expect(announce).toHaveAttribute("aria-live", "polite");
    const before = (await view.boundingBox())!;
    stats.refuse(503);
    stats.dropNow();
    const card = page.locator('[data-testid="kb-term-overlay"][data-overlay="reconnecting"]');
    await expect(card).toBeVisible({ timeout: 20_000 });
    await expect(page.locator('[data-testid="kb-term-overlay-action"]')).toHaveText("Reconnect now");
    await expect(announce).toHaveText("Reconnecting");
    const during = (await view.boundingBox())!;
    expect(during).toEqual(before);
    // The card sits inside the pane's box, not outside it.
    const box = (await card.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(before.x - 1);
    expect(box.y).toBeGreaterThanOrEqual(before.y - 1);
    expect(box.x + box.width).toBeLessThanOrEqual(before.x + before.width + 1);
    expect(box.y + box.height).toBeLessThanOrEqual(before.y + before.height + 1);
    // Pressed while it still refuses: a recovery that comes by itself would take the button away under the press.
    const asked = stats.tickets;
    await page.locator('[data-testid="kb-term-overlay-action"]').click();
    await expect.poll(() => stats.tickets).toBeGreaterThan(asked);
    stats.refuse(null);
    await expect(view).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await expect(page.locator('[data-testid="kb-term-overlay"]')).toHaveCount(0);
    expect(await view.boundingBox()).toEqual(before);
  });

  test("an ended session shows the exit card and Back to terminals leaves the terminal page", async ({ page }) => {
    await installFakeTerminal(page, { total: 200, seedLines: 100, exitCode: 3 });
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    const card = page.locator('[data-testid="kb-term-overlay"][data-overlay="ended"]');
    await expect(card).toBeVisible({ timeout: 30_000 });
    await expect(card).toContainText("exited with code 3");
    await page.locator('[data-testid="kb-term-overlay-action"]').click();
    await expect(page).not.toHaveURL(new RegExp(`/term/${TERM_ID}$`));
  });

  test("BA11Y the pane is a named region and the rail tabs follow the tabs pattern", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expectLive(page);
    await expect(page.getByRole("region", { name: /terminal/ }).first()).toBeVisible();
    const list = page.getByRole("tablist");
    await expect(list.getByRole("tab")).toHaveCount(RAIL_TABS.length);
    await expect(list.locator('[role="tab"][tabindex="0"]')).toHaveCount(1);
    const active = list.locator('[role="tab"][aria-selected="true"]');
    await active.focus();
    const before = await active.getAttribute("id");
    await page.keyboard.press("ArrowRight");
    const moved = list.locator('[role="tab"][aria-selected="true"]');
    expect(await moved.getAttribute("id")).not.toBe(before);
    await expect(page.getByRole("tabpanel")).toHaveAttribute("aria-labelledby", (await moved.getAttribute("id")) ?? "");
  });
});

test.describe("CMDPALETTE command palette", () => {
  test("the header Commands button opens the palette and a paste-mode entry issues exactly one paste, no Enter", async ({ page }) => {
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true, harness: "claude" });
    await admit(page);
    await page.route("**/api/terms/commands", async (route) => {
      await route.fulfill({
        json: {
          rev: 1,
          harnesses: {
            claude: {
              groups: [
                {
                  id: "palette-e2e",
                  label: "Palette e2e",
                  origin: "default",
                  items: [{ id: "pe-compact", kind: "command", label: "/palette-compact", text: "/palette-compact", mode: "paste", origin: "default" }],
                },
              ],
            },
          },
        },
      });
    });
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expectLive(page);
    await page.locator('[data-testid="kb-term-commands-btn"]').click();
    const dialog = page.getByRole("dialog", { name: "Commands" });
    await expect(dialog).toBeVisible();
    await dialog.getByRole("option", { name: /\/palette-compact/ }).click();
    await expect(dialog).toBeHidden();
    await expect.poll(() => stats.drive.filter((c: { op: string }) => c.op === "paste").length).toBe(1);
    const paste = stats.drive.find((c: { op: string }) => c.op === "paste");
    expect(paste.json).toEqual({ text: "/palette-compact" });
    expect(stats.drive.filter((c: { op: string }) => c.op === "enter")).toHaveLength(0);
  });
});

test.describe("TERMSWITCH header switcher", () => {
  const OTHER_ID = "t-e2e-2";

  function termRow(id: string, blocked: boolean) {
    return {
      id,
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
      grid_owner: null,
      conf_version: 1,
      anchor_pid: null,
      stale: false,
      session_id: null,
      state: "working",
      blocked,
    };
  }

  test("a blocked terminal shows badge 1 and keeps its place; a row click and Alt+ArrowDown with the pane focused both navigate", async ({
    page,
  }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.continue();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ terms: [termRow(TERM_ID, false), termRow(OTHER_ID, true)] }),
      });
    });
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expectLive(page);
    const btn = page.locator('[data-testid="kb-term-switcher-btn"]');
    await expect(btn).toBeVisible({ timeout: 15_000 });
    await expect(page.locator('[data-testid="kb-term-switcher-needs"]')).toHaveText("1");
    await btn.click();
    const rows = page.locator('[data-testid="kb-term-switcher-row"]');
    await expect(rows).toHaveCount(2);
    await expect(rows.nth(1)).toHaveAttribute("data-term", OTHER_ID);
    await expect(rows.nth(1)).toContainText("needs you");
    // TERMUI: every row says what its terminal is doing (run word, then the headline), and the popover
    // opens with a tally of the live terminals by state. A needs-you row's attention mark IS the words
    // "needs you" (asserted above), so its line is the headline alone: the popover never says them twice.
    await expect(rows.nth(1)).toHaveAttribute("data-run", "needs");
    await expect(rows.nth(1).locator('[data-testid="kb-term-switcher-doing"]')).toHaveText("Waiting for you");
    expect(((await rows.nth(1).innerText()).match(/needs you/gi) ?? []).length, "needs you is said once in the row").toBe(1);
    await expect(rows.first()).toHaveAttribute("data-run", "working");
    await expect(rows.first().locator('[data-testid="kb-term-switcher-doing"]')).toHaveText("working");
    await expect(page.locator('[data-testid="kb-term-switcher-tally"]')).toBeVisible();
    await rows.nth(1).click();
    await expect(page).toHaveURL(new RegExp(`/terminals/${OTHER_ID}$`));
    await expectLive(page);
    // Pane focused: the chord is taken before xterm sees it.
    await page.locator(VIEW).click();
    await page.keyboard.press("Alt+ArrowDown");
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
  });
  test.describe("phone", () => {
    test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

    test("the popover opens inside the viewport, not clipped off the left edge", async ({ page }) => {
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await admit(page);
      await page.route("**/api/terms", (route) => {
        if (route.request().method() !== "GET") return route.continue();
        return route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({ terms: [termRow(TERM_ID, false), termRow(OTHER_ID, true)] }),
        });
      });
      await page.goto(`${BASE}/terminals/${TERM_ID}`);
      const btn = page.locator('[data-testid="kb-term-switcher-btn"]');
      await expect(btn).toBeVisible({ timeout: 15_000 });
      await btn.click();
      const pop = page.locator('[data-testid="kb-term-switcher-pop"]');
      await expect(pop).toBeVisible();
      const box = await pop.boundingBox();
      expect(box).not.toBeNull();
      expect(box!.x).toBeGreaterThanOrEqual(0);
      expect(box!.x + box!.width).toBeLessThanOrEqual(390);
      const row = page.locator('[data-testid="kb-term-switcher-row"]').first();
      expect((await row.boundingBox())!.height).toBeGreaterThanOrEqual(40);
    });
  });
});

test.describe("TIDY2 ended card Restart", () => {
  test("Restart on the ended card resumes the same session and opens the new terminal", async ({ page }) => {
    await installFakeTerminal(page, { total: 200, seedLines: 100, exitCode: 3 });
    await admit(page);
    const launches: unknown[] = [];
    const kills: string[] = [];
    await page.route("**/api/terms", async (route) => {
      if (route.request().method() !== "POST") return route.fallback();
      launches.push(route.request().postDataJSON());
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ id: "t-new" }) });
    });
    await page.route("**/api/terms/*/kill", async (route) => {
      kills.push(route.request().url());
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ exit_code: 3 }) });
    });
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    const card = page.locator('[data-testid="kb-term-overlay"][data-overlay="ended"]');
    await expect(card).toBeVisible({ timeout: 30_000 });
    await expect(card.locator('[data-testid="kb-term-overlay-action"]')).toHaveText("Back to terminals");
    await card.locator('[data-testid="kb-term-overlay-restart"]').click();
    await expect(page).toHaveURL(/\/terminals\/t-new$/, { timeout: 15_000 });
    expect(launches).toHaveLength(1);
    expect(launches[0]).toMatchObject({ resume_sid: SID });
    await expect.poll(() => kills.length, { timeout: 10_000 }).toBe(1);
    expect(kills[0]).toContain(`/api/terms/${TERM_ID}/kill`);
  });
});
