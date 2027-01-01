import { test, expect, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal } from "./fixtures/fake-tap.mjs";
import { typedInto } from "./fixtures/reader";
import { awaitFitSettled } from "./fixtures/term-fit";

// The keyboard follows a click into the terminal it opens, and stays where it is after a switch made with the
// keyboard and when the reader has put the focus somewhere else meanwhile; Back from a terminal takes it
// along. Each terminal has a fake tap of its own, so what is typed is told apart; a local attach holds the
// grids, so nothing takes them.
// CHROMIUM desktop only.

type Tap = { inputs: string[] };

/** The page as the fake tap of ONE terminal sees it: its "any terminal" routes answer for `id` alone. */
function only(page: Page, id: string) {
  const mine = (url: string): string => url.replace("/terms/*/", `/terms/${id}/`);
  return {
    route: (url: string, handler: Parameters<Page["route"]>[1]) => page.route(mine(url), handler),
    routeWebSocket: (url: string, handler: Parameters<Page["routeWebSocket"]>[1]) => page.routeWebSocket(mine(url), handler),
  };
}

/** Terminals of one project; the column lists them in this order. The first one is open. */
async function openFirst(page: Page, ids: readonly string[], cwds: readonly string[] = [], asks: readonly string[] = []): Promise<Record<string, Tap>> {
  const tap: Record<string, Tap> = {};
  for (const id of ids) tap[id] = (await installFakeTerminal(only(page, id), { total: 100, seedLines: 100 })) as Tap;
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const terms = ids.map((id, i) => ({
      id,
      harness: "omp",
      cwd: cwds[i] ?? "/synthetic/one",
      started_unix: 1760000000 + i,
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
      blocked: asks.includes(id),
    }));
    return route.fulfill({ json: { terms } });
  });
  // The hover preview of a mark reads the screen: not what this is about.
  await page.route("**/api/terms/*/read", (route) => route.fulfill({ json: { text: "", truncated: false } }));
  await page.goto(`${BASE}/terminals/${ids[0]}`);
  await expectLive(page, ids[0]);
  return tap;
}

const mark = (page: Page, id: string): Locator => page.locator(`[data-testid="switch-row"][data-term="${id}"]`);
const keyboardOf = (page: Page, id: string): Locator => page.locator(`[data-kb-pane="${id}"] .xterm-helper-textarea`);

/** `id` is the page's terminal, live and fitted: whatever moves the focus once it is live has done so. */
async function expectLive(page: Page, id: string): Promise<void> {
  await expect(page).toHaveURL(`${BASE}/terminals/${id}`);
  await expect(page.locator(`[data-kb-pane="${id}"] [data-kb-term]`)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await awaitFitSettled(page);
}

/** What was typed into each terminal so far. */
const typed = (tap: Record<string, Tap>): Record<string, string> =>
  Object.fromEntries(Object.entries(tap).map(([id, t]) => [id, typedInto(t)]));

test.describe("The keyboard follows a click into a terminal", () => {
  test.use({ viewport: { width: 1280, height: 800 } });
  test.setTimeout(120_000);

  test("a click on a mark: the terminal that opens takes the typing, the keys of the column included; Back takes the keyboard along", async ({ page }) => {
    const tap = await openFirst(page, ["kb1", "kb2", "kb3"]);
    await mark(page, "kb2").click();
    await expectLive(page, "kb2");
    await expect(keyboardOf(page, "kb2")).toBeFocused();
    expect(typed(tap), "opening it types nothing").toEqual({ kb1: "", kb2: "", kb3: "" });

    await page.keyboard.type("ls]n");
    await expect.poll(() => typed(tap)).toEqual({ kb1: "", kb2: "ls]n", kb3: "" });
    await expect(page).toHaveURL(`${BASE}/terminals/kb2`);

    await page.goBack();
    await expectLive(page, "kb1");
    await expect(keyboardOf(page, "kb1"), "the keyboard was in a terminal, and is in the one shown now").toBeFocused();
  });

  test("Enter on a mark and ] keep the focus in the column, on the terminal that opened", async ({ page }) => {
    const tap = await openFirst(page, ["kb1", "kb2", "kb3"]);
    await mark(page, "kb1").focus();
    await page.keyboard.press("ArrowDown");
    await expect(mark(page, "kb2")).toBeFocused();

    await page.keyboard.press("Enter");
    await expectLive(page, "kb2");
    await expect(mark(page, "kb2")).toHaveAttribute("aria-current", "page");
    await expect(mark(page, "kb2")).toBeFocused();

    await page.keyboard.press("]");
    await expectLive(page, "kb3");
    await expect(mark(page, "kb3")).toHaveAttribute("aria-current", "page");
    await expect(mark(page, "kb3")).toBeFocused();
    expect(typed(tap)).toEqual({ kb1: "", kb2: "", kb3: "" });
  });

  test("the focus put on another mark before the terminal is live stays there", async ({ page }) => {
    const tap = await openFirst(page, ["kb1", "kb2", "kb3"]);
    let release = (): void => {};
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    await page.route("**/api/terms/kb2/ticket", async (route) => {
      await held;
      await route.fallback();
    });

    await mark(page, "kb2").click();
    // The switch is drawn, and the focus is where it was: the mark did not move.
    await expect(mark(page, "kb2")).toHaveAttribute("aria-current", "page");
    await expect(mark(page, "kb2")).toBeFocused();
    await expect(page.locator('[data-kb-pane="kb2"] [data-kb-term]')).toHaveAttribute("data-kb-term-phase", "connecting");
    await mark(page, "kb3").focus();

    release();
    await expectLive(page, "kb2");
    await expect(mark(page, "kb3")).toBeFocused();
    expect(typed(tap)).toEqual({ kb1: "", kb2: "", kb3: "" });
  });

  test("Enter held on a row of the switcher types nothing into the terminal that opens", async ({ page }) => {
    const tap = await openFirst(page, ["kb1", "kb2"]);
    await page.getByTestId("kb-term-switcher-btn").click();
    await expect(page.getByTestId("kb-term-switcher-field")).toBeFocused();
    await expect(page.locator('[data-testid="kb-term-switcher-row"][data-term="kb2"]')).toHaveAttribute("data-active", "true");

    await page.keyboard.down("Enter");
    await expectLive(page, "kb2");
    await expect(keyboardOf(page, "kb2")).toBeFocused();
    // A key that is down already repeats.
    for (let i = 0; i < 3; i += 1) await page.keyboard.down("Enter");
    await page.keyboard.up("Enter");
    await page.keyboard.type("x");
    // A repeat that got through would stand before the letter on the same connection.
    await expect.poll(() => typed(tap)).toEqual({ kb1: "", kb2: "x" });
  });

  test("KEYJUMP: the key opens the list inside the terminal; a name and Enter go there, the key and Enter back", async ({ page }) => {
    // The three terminals differ by their project here.
    const tap = await openFirst(page, ["kb1", "kb2", "kb3"], ["/synthetic/one", "/synthetic/two", "/synthetic/three"]);
    await keyboardOf(page, "kb1").focus();
    const field = page.getByTestId("kb-term-switcher-field");

    // Open and shut: the keyboard is back in the terminal, which has seen nothing.
    await page.keyboard.press("Alt+j");
    await expect(field).toBeFocused();
    await page.keyboard.press("Alt+j");
    await expect(field).toHaveCount(0);
    await expect(keyboardOf(page, "kb1")).toBeFocused();

    await page.keyboard.press("Alt+j");
    await page.keyboard.type("THREE");
    await expect(page.getByTestId("kb-term-switcher-row")).toHaveCount(1);
    await page.keyboard.press("Enter");
    await expectLive(page, "kb3");
    await expect(keyboardOf(page, "kb3")).toBeFocused();
    await page.keyboard.type("x");
    await expect.poll(() => typed(tap)).toEqual({ kb1: "", kb2: "", kb3: "x" });

    await page.keyboard.press("Alt+j");
    await expect(page.locator('[data-testid="kb-term-switcher-row"][data-term="kb1"]')).toHaveAttribute("aria-selected", "true");
    await page.keyboard.press("Enter");
    await expectLive(page, "kb1");
    await expect(keyboardOf(page, "kb1")).toBeFocused();
    await page.keyboard.type("y");
    await expect.poll(() => typed(tap)).toEqual({ kb1: "y", kb2: "", kb3: "x" });
  });

  test("SIDEARROWS: Alt+Right goes to the terminal that asks, Alt+Left back to where he was, and no program gets a key", async ({ page }) => {
    const tap = await openFirst(page, ["kb1", "kb2", "kb3"], [], ["kb3"]);
    await keyboardOf(page, "kb1").focus();

    await page.keyboard.press("Alt+ArrowRight");
    await expect(page).toHaveURL(`${BASE}/terminals/kb3`);
    await expectLive(page, "kb3");
    await expect(keyboardOf(page, "kb3")).toBeFocused();
    await page.keyboard.type("x");
    await expect.poll(() => typed(tap)).toEqual({ kb1: "", kb2: "", kb3: "x" });

    await page.keyboard.press("Alt+ArrowLeft");
    await expect(page).toHaveURL(`${BASE}/terminals/kb1`);
    await expectLive(page, "kb1");
    await expect(keyboardOf(page, "kb1")).toBeFocused();
    await page.keyboard.type("y");
    await expect.poll(() => typed(tap)).toEqual({ kb1: "y", kb2: "", kb3: "x" });
  });
});
