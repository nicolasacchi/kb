import { test, expect, type ElementHandle, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID } from "./fixtures/fake-tap.mjs";
import { agentsAnswer, mockAgents } from "./fixtures/agents-mock";
import { mockView } from "./fixtures/conv-view-mock";
import { MORE_CONVERSATION, PANEL, READER, seedReaderMode, typedInto } from "./fixtures/reader";
import { TERM_MORE_MENU } from "./fixtures/term-more";

// Two terminals side by side: `/terminals/<left>?beside=<right>`. Each terminal has a fake tap of its own, so
// its grid, its connection and what is typed into it are told apart from the other one's.
//
// "One take" is proved by state, never by a wait for silence: a grid that follows sends nothing when its size
// is right already, so once the terminal fits its box (`expectFitted`) no further take is due, and one sent for
// a box on the way has been counted by then. CHROMIUM desktop only.

type Take = { cols: number; rows: number };
interface Tap {
  drive: { op: string; json: Record<string, unknown> | null }[];
  inputs: string[];
  sockets: number;
  closes: number[];
  /** Close its connections from the server's side. */
  dropNow(): void;
}
interface Terms {
  tap: Record<string, Tap>;
  /** Terminals whose session asks a question, from the next live-status read on. */
  asking: Set<string>;
  /** Terminals the page has ended, in order. */
  kills: string[];
}
type XtermHost = HTMLElement & { __kbTerm?: { cols: number; rows: number; options: { fontSize?: number } } };

const COMMAND = "/split-note";
const SLOW = 30_000;

/** The session bound to a terminal: the first one's is the session whose conversation `mockView` answers. */
const sidOf = (id: string): string => (id === "kb1" ? SID : `${SID}-${id}`);

/** The page as the fake tap of ONE terminal sees it: its "any terminal" routes answer for `id` alone. */
function only(page: Page, id: string) {
  const mine = (url: string | RegExp): string | RegExp =>
    typeof url === "string" ? url.replace("/terms/*/", `/terms/${id}/`) : new RegExp(url.source.replace("[^/]+", id));
  return {
    route: (url: string | RegExp, handler: Parameters<Page["route"]>[1]) => page.route(mine(url), handler),
    routeWebSocket: (url: string | RegExp, handler: Parameters<Page["routeWebSocket"]>[1]) => page.routeWebSocket(mine(url), handler),
  };
}

/** Terminals with a free grid that the web may take. `own`: more options for one terminal's tap. */
async function terminals(page: Page, ids: readonly string[], own: Record<string, Record<string, unknown>> = {}): Promise<Terms> {
  const t: Terms = { tap: {}, asking: new Set(), kills: [] };
  for (const id of ids) {
    t.tap[id] = (await installFakeTerminal(only(page, id), {
      total: 100,
      seedLines: 100,
      drive: true,
      followTakes: true,
      gridOwner: null,
      ...own[id],
    })) as Tap;
  }
  const harnessOf = (id: string): string => (own[id]?.harness as string | undefined) ?? "omp";
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const terms = ids.map((id, i) => {
      const grid = takes(t, id).at(-1);
      return {
        id,
        harness: harnessOf(id),
        cwd: `/synthetic/${id}`,
        started_unix: 1760000000 - i,
        resume_sid: null,
        pane_pid: 1,
        cols: grid?.cols ?? 120,
        rows: grid?.rows ?? 40,
        bracket_paste_flag: false,
        // A tap with an exit closes its stream with it, and the list says so.
        pane_dead: own[id]?.exitCode !== undefined,
        exit_code: own[id]?.exitCode ?? null,
        grid_owner: grid ? "kb-term" : null,
        conf_version: 1,
        anchor_pid: null,
        stale: false,
        session_id: sidOf(id),
      };
    });
    return route.fulfill({ json: { terms } });
  });
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({
      json: {
        sessions: ids.map((id) => ({
          session_id: sidOf(id),
          harness: harnessOf(id),
          holder: "agent",
          state: "working",
          source: "hook",
          confidence: "observed",
          since_unix: 1760000000,
          since_secs: 10,
          resume: "",
          term: id,
          blocked: t.asking.has(id),
          ...(t.asking.has(id) ? { blocked_since_unix: 1760000000, detail_reason: "synthetic question" } : {}),
        })),
      },
    }),
  );
  await page.route("**/api/terms/*/kill", (route) => {
    t.kills.push(new URL(route.request().url()).pathname.split("/").at(-2)!);
    return route.fulfill({ json: { exit_code: 0 } });
  });
  // The hover preview of a mark reads the screen: not what this is about.
  await page.route("**/api/terms/*/read", (route) => route.fulfill({ json: { text: "", truncated: false } }));
  return t;
}

const takes = (t: Terms, id: string): Take[] =>
  t.tap[id].drive.filter((c) => c.op === "take-size").map((c) => c.json as unknown as Take);
const pasted = (t: Terms, id: string): unknown[] => t.tap[id].drive.filter((c) => c.op === "paste").map((c) => c.json?.text);

const pane = (page: Page, id: string): Locator => page.locator(`[data-kb-pane="${id}"]`);
const panes = (page: Page): Locator => page.locator("[data-kb-pane]");
const keyboardOf = (page: Page, id: string): Locator => pane(page, id).locator(".xterm-helper-textarea");
const url = (path: string): string => `${BASE}/terminals/${path}`;

/** The panes on the page by id, each with its side (null: alone on the page). */
async function expectSides(page: Page, sides: Record<string, "left" | "right" | null>): Promise<void> {
  await expect
    .poll(
      () => panes(page).evaluateAll((els) => Object.fromEntries(els.map((el) => [el.getAttribute("data-kb-pane"), el.getAttribute("data-side")]))),
      { timeout: SLOW },
    )
    .toEqual(sides);
}

async function expectActive(page: Page, id: string): Promise<void> {
  await expect(page.locator("[data-kb-pane][data-active]")).toHaveAttribute("data-kb-pane", id);
}

/**
 * The terminal is live and its grid is the one its box holds at `font` px: under one cell is left below it
 * and, beside the gutter of its own scrollbar, to its right.
 */
async function expectFitted(page: Page, id: string, font = 14): Promise<void> {
  const host = pane(page, id).locator("[data-kb-term]");
  await expect(host).toHaveAttribute("data-kb-term-phase", "live", { timeout: SLOW });
  await expect
    .poll(
      () =>
        host.evaluate((el, px) => {
          const term = (el as XtermHost).__kbTerm;
          const screen = el.querySelector(".xterm-screen")?.getBoundingClientRect();
          if (term === undefined || screen === undefined) return "no terminal yet";
          const gutter = el.querySelector<HTMLElement>(".xterm-scrollable-element > .scrollbar.vertical")?.offsetWidth ?? 0;
          const right = el.clientWidth - gutter - screen.width;
          const bottom = el.clientHeight - screen.height;
          // A canvas is a whole number of px wide, its cells need not be: hence the 1.
          const fits =
            el.getAttribute("data-kb-term-fit") === "settled" &&
            term.options.fontSize === px &&
            right > -1 &&
            right < screen.width / term.cols + 1 &&
            bottom > -1 &&
            bottom < screen.height / term.rows + 1;
          return fits ? "fitted" : `${term.cols}x${term.rows} at ${term.options.fontSize} px, ${right} px free beside it, ${bottom} px below`;
        }, font),
      { timeout: SLOW },
    )
    .toBe("fitted");
}

/** Terminal `id` has taken its grid `n` times in all, the last time for the box it has now. */
async function expectTakes(page: Page, t: Terms, id: string, n: number, font?: number): Promise<void> {
  await expect.poll(() => takes(t, id).length, { timeout: SLOW, message: `takes of ${id}` }).toBe(n);
  await expectFitted(page, id, font);
  expect(takes(t, id), `takes of ${id} once it fits`).toHaveLength(n);
}

interface Nodes {
  pane: ElementHandle;
  xterm: ElementHandle;
}
/** The elements of a pane now, to see later that they are the same ones. */
async function nodesOf(page: Page, id: string): Promise<Nodes> {
  return {
    pane: (await pane(page, id).elementHandle())!,
    xterm: (await pane(page, id).locator(".xterm").elementHandle())!,
  };
}
async function expectSameNodes(page: Page, id: string, was: Nodes): Promise<void> {
  const same = await pane(page, id).evaluate(
    (el, old) => ({ pane: el === old.pane, xterm: el.querySelector(".xterm") === old.xterm }),
    was,
  );
  expect(same, `the elements of ${id}`).toEqual({ pane: true, xterm: true });
}

/** A row of the More menu in the title bar of `id`. */
async function pressMore(page: Page, id: string, row: string): Promise<void> {
  await pane(page, id).getByTestId("kb-term-more").click();
  await page.locator(TERM_MORE_MENU).getByTestId(row).click();
}

/** Two terminals on the page from its address, both at rest. The left one is active. */
async function openTwo(page: Page): Promise<void> {
  await page.goto(url("kb1?beside=kb2"));
  await expectSides(page, { kb1: "left", kb2: "right" });
  await expectFitted(page, "kb1");
  await expectFitted(page, "kb2");
}

/** Open `kb2` beside `kb1`, which is on the page: More, Open beside, the terminal. */
async function openBeside(page: Page): Promise<void> {
  await pressMore(page, "kb1", "kb-term-more-beside");
  await expect(page.getByTestId("kb-term-switcher-asking")).toBeVisible();
  await page.locator('[data-testid="kb-term-switcher-row"][data-term="kb2"]').click();
  await expect(page).toHaveURL(url("kb1?beside=kb2"));
  await expectSides(page, { kb1: "left", kb2: "right" });
  await expectFitted(page, "kb1");
  await expectFitted(page, "kb2");
}

/** `kb1` and `kb2`; the session of `kb1` has a conversation, which opens in its pane. */
async function withConversation(page: Page): Promise<Terms> {
  await seedReaderMode(page, "pane");
  const rule = "─".repeat(60);
  const prompt = `\r\n${rule}\r\n> \r\n${rule}\r\n  status line\r\n  mode line\u001b[3A\u001b[3G`;
  const t = await terminals(page, ["kb1", "kb2"], { kb1: { harness: "claude", tailText: prompt } });
  await mockView(page, 12);
  return t;
}
async function openConversation(page: Page): Promise<void> {
  await pressMore(page, "kb1", MORE_CONVERSATION);
  await expect(pane(page, "kb1").locator(READER)).toBeVisible({ timeout: SLOW });
  await expect(pane(page, "kb1").locator(PANEL)).toHaveAttribute("data-kb-reader", "pane");
}

/** The catalogue of an omp terminal holds one command, which pastes COMMAND. */
async function oneCommand(page: Page): Promise<void> {
  const items = [{ id: "s1", kind: "command", label: COMMAND, text: COMMAND, mode: "paste", origin: "default" }];
  await page.route("**/api/terms/commands", (route) =>
    route.fulfill({
      json: { rev: 1, harnesses: { claude: { groups: [] }, omp: { groups: [{ id: "g", label: "Split", origin: "default", items }] } } },
    }),
  );
}

/** `id` asks a question, and the page knows it. */
async function asks(page: Page, t: Terms, id: string): Promise<void> {
  t.asking.add(id);
  await expect(page.locator(`[data-testid="switch-row"][data-term="${id}"]`)).toHaveAttribute("data-run", "needs", { timeout: SLOW });
}

/** The browser keeps `value` under `key` before the page loads. */
async function stored(page: Page, key: string, value: string): Promise<void> {
  await page.addInitScript(([k, v]) => window.localStorage.setItem(k, v), [key, value] as const);
}

/**
 * How full screen is done, said before the page loads: the browser's own, which the panel asks for only where
 * Escape can be locked, or the panel over the window by CSS.
 */
async function fullScreenBy(page: Page, how: "browser" | "window"): Promise<void> {
  await page.addInitScript((native) => {
    const value = native ? { lock: async () => {}, unlock: () => {} } : undefined;
    Object.defineProperty(navigator, "keyboard", { value, configurable: true });
  }, how === "browser");
}

/** `id` alone covers the window, and the browser itself is full screen, for the whole page, or not. */
async function expectFull(page: Page, id: string, how: "browser" | "window"): Promise<void> {
  await expect(page.locator("[data-kb-cover]")).toHaveCount(1);
  await expect(pane(page, id)).toHaveAttribute("data-kb-cover", "");
  const root = (): Promise<boolean> => page.evaluate(() => document.fullscreenElement === document.documentElement);
  await expect.poll(root, { message: "the browser's own full screen" }).toBe(how === "browser");
  await expect
    .poll(() => pane(page, id).evaluate((el) => {
      const r = el.getBoundingClientRect();
      return [r.left, r.top, r.width - window.innerWidth, r.height - window.innerHeight].map(Math.round);
    }))
    .toEqual([0, 0, 0, 0]);
}
async function expectNotFull(page: Page): Promise<void> {
  await expect(page.locator("[data-kb-cover]")).toHaveCount(0);
  await expect.poll(() => page.evaluate(() => document.fullscreenElement === null)).toBe(true);
}

/** From now on a ticket for `id` is answered only after `release`: a dropped connection stays down until then. */
async function holdTickets(page: Page, id: string): Promise<{ asked: () => number; release: () => void }> {
  let asked = 0;
  let release = (): void => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route(`**/api/terms/${id}/ticket`, async (route) => {
    asked += 1;
    await held;
    await route.fallback();
  });
  return { asked: () => asked, release };
}

test.describe("Two terminals side by side", () => {
  test.use({ viewport: { width: 1440, height: 800 } });
  test.setTimeout(150_000);

  test("Open beside in More: the new address, one take per terminal, and the typing goes to the new one only", async ({ page }) => {
    const t = await terminals(page, ["kb1", "kb2", "kb3"]);
    await page.goto(url("kb1"));
    await expectFitted(page, "kb1");
    const before = takes(t, "kb1").length;

    await openBeside(page);
    await expectTakes(page, t, "kb1", before + 1);
    await expectTakes(page, t, "kb2", 1);
    expect(t.tap.kb1.sockets).toBe(1);

    await expect(keyboardOf(page, "kb2")).toBeFocused();
    await page.keyboard.type("ls");
    await expect.poll(() => typedInto(t.tap.kb2)).toBe("ls");
    expect(typedInto(t.tap.kb1)).toBe("");
  });

  test("a reload, Back and Forward show the same panes, and the one that stays keeps its connection", async ({ page }) => {
    const t = await terminals(page, ["kb1", "kb2"]);
    await page.goto(url("kb1"));
    await expectFitted(page, "kb1");
    await openBeside(page);
    await expectActive(page, "kb2");

    await page.reload();
    await expect(page).toHaveURL(url("kb1?beside=kb2"));
    await expectSides(page, { kb1: "left", kb2: "right" });
    await expectActive(page, "kb1");
    await expectFitted(page, "kb1");
    await expectFitted(page, "kb2");
    const { sockets } = t.tap.kb1;
    const left = await nodesOf(page, "kb1");

    await page.goBack();
    await expect(page).toHaveURL(url("kb1"));
    await expectSides(page, { kb1: null });
    await expectFitted(page, "kb1");
    await expectSameNodes(page, "kb1", left);

    await page.goForward();
    await expect(page).toHaveURL(url("kb1?beside=kb2"));
    await expectSides(page, { kb1: "left", kb2: "right" });
    await expectFitted(page, "kb1");
    await expectFitted(page, "kb2");
    await expectSameNodes(page, "kb1", left);
    expect(t.tap.kb1.sockets, "no second connection for the one that stays").toBe(sockets);
  });

  test("Back to the entry that opened a pane: the active pane is still the one with the keyboard", async ({ page }) => {
    const t = await terminals(page, ["kb1", "kb2", "kb3"]);
    await page.goto(url("kb1"));
    await expectFitted(page, "kb1");
    await openBeside(page);
    await page.locator('[data-testid="switch-row"][data-term="kb3"]').click();
    await expect(page).toHaveURL(url("kb1?beside=kb3"));
    await expectFitted(page, "kb3");
    await expect(keyboardOf(page, "kb3")).toBeFocused();
    await pane(page, "kb1").locator(".xterm-screen").click();
    await expectActive(page, "kb1");

    await page.goBack();
    await expect(page).toHaveURL(url("kb1?beside=kb2"));
    await expectSides(page, { kb1: "left", kb2: "right" });
    await expectFitted(page, "kb2");
    await expectActive(page, "kb1");
    await expect(keyboardOf(page, "kb1")).toBeFocused();
    await page.keyboard.type("z");
    await expect.poll(() => typedInto(t.tap.kb1)).toBe("z");
    expect([typedInto(t.tap.kb2), typedInto(t.tap.kb3)]).toEqual(["", ""]);
  });

  test("the divider: a drag takes nothing before the release and once per pane after it, a double click once per pane", async ({ page }) => {
    const t = await terminals(page, ["kb1", "kb2"]);
    await openTwo(page);
    const [n1, n2] = [takes(t, "kb1").length, takes(t, "kb2").length];
    const [was1, was2] = [takes(t, "kb1").at(-1)!.cols, takes(t, "kb2").at(-1)!.cols];
    const divider = page.getByTestId("split-divider");
    const box = (await divider.boundingBox())!;
    const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];

    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + 160, y, { steps: 8 });
    // Both terminals have settled in their new boxes and say that their grids do not match them: nobody took.
    for (const id of ["kb1", "kb2"]) {
      await expect(pane(page, id).locator('[data-attn="mismatch"]').first()).toBeVisible({ timeout: SLOW });
    }
    expect([takes(t, "kb1").length, takes(t, "kb2").length], "no take while the divider is held").toEqual([n1, n2]);

    await page.mouse.up();
    await expectTakes(page, t, "kb1", n1 + 1);
    await expectTakes(page, t, "kb2", n2 + 1);
    expect(takes(t, "kb1").at(-1)!.cols).toBeGreaterThan(was1);
    expect(takes(t, "kb2").at(-1)!.cols).toBeLessThan(was2);

    await divider.dblclick();
    await expect(divider).toHaveAttribute("aria-valuenow", "50");
    await expectTakes(page, t, "kb1", n1 + 2);
    await expectTakes(page, t, "kb2", n2 + 2);
  });

  test("the divider: five presses of Right are one take per pane, after the last one", async ({ page }) => {
    // The page's clock is held during the presses, so how long they take on this machine does not decide
    // whether they are one run.
    await page.clock.install();
    const t = await terminals(page, ["kb1", "kb2"]);
    await openTwo(page);
    const [n1, n2] = [takes(t, "kb1").length, takes(t, "kb2").length];
    const divider = page.getByTestId("split-divider");
    await divider.focus();
    await expect(divider).toHaveAttribute("aria-valuenow", "50");

    await page.clock.pauseAt((await page.evaluate(() => Date.now())) + 10_000);
    for (const share of [52, 54, 56, 58, 60]) {
      await page.keyboard.press("ArrowRight");
      await expect(divider).toHaveAttribute("aria-valuenow", String(share));
      // Time enough for a take that would not wait for the end of the run.
      await page.clock.runFor(100);
    }
    expect([takes(t, "kb1").length, takes(t, "kb2").length], "no take during the run").toEqual([n1, n2]);

    await page.clock.resume();
    await expectTakes(page, t, "kb1", n1 + 1);
    await expectTakes(page, t, "kb2", n2 + 1);
  });

  test("a third terminal from the column takes the active pane's place; the other pane is not touched", async ({ page }) => {
    const t = await terminals(page, ["kb1", "kb2", "kb3"]);
    await openTwo(page);
    await keyboardOf(page, "kb2").focus();
    await expectActive(page, "kb2");
    const left = await nodesOf(page, "kb1");
    const before = takes(t, "kb1").length;

    await page.locator('[data-testid="switch-row"][data-term="kb3"]').click();
    await expect(page).toHaveURL(url("kb1?beside=kb3"));
    await expectSides(page, { kb1: "left", kb3: "right" });
    await expectActive(page, "kb3");
    await expectFitted(page, "kb3");
    await expectSameNodes(page, "kb1", left);
    expect(t.tap.kb1).toMatchObject({ sockets: 1, closes: [] });
    expect(takes(t, "kb1")).toHaveLength(before);
  });

  test("closing one leaves the other wider with one take, the same connection and the keyboard", async ({ page }) => {
    const t = await terminals(page, ["kb1", "kb2"]);
    await openTwo(page);
    await keyboardOf(page, "kb2").focus();
    await expectActive(page, "kb2");
    const before = takes(t, "kb1").length;
    const { cols } = takes(t, "kb1").at(-1)!;
    const left = await nodesOf(page, "kb1");

    await pane(page, "kb2").getByTestId("kb-term-close").click();
    await expect(page).toHaveURL(url("kb1"));
    await expectSides(page, { kb1: null });
    await expect(keyboardOf(page, "kb1")).toBeFocused();
    await expectTakes(page, t, "kb1", before + 1);
    expect(takes(t, "kb1").at(-1)!.cols).toBeGreaterThan(cols);
    await expectSameNodes(page, "kb1", left);
    expect(t.tap.kb1).toMatchObject({ sockets: 1, closes: [] });
    await expect.poll(() => t.tap.kb2.closes.length, { message: "Close disconnects" }).toBe(1);
  });

  test("closing one under an agent that is open larger: Back closes the agent and connects nothing again", async ({ page }) => {
    const t = await withConversation(page);
    await mockAgents(page, agentsAnswer("workflow-open"));
    await openTwo(page);
    await openConversation(page);
    const agent = "a0000000000000001";
    const larger = pane(page, "kb1").getByTestId("agent-large");
    // The panels are the active pane's: the line of this one makes it active and opens its tab.
    await pane(page, "kb1").getByTestId("agents-line").click();
    await expectActive(page, "kb1");
    await expect(page.locator('[data-testid="term-tab-agents"]')).toHaveAttribute("aria-selected", "true");
    await page.locator(`[data-testid="agents-tab"] [data-testid="agent-row"][data-agent="${agent}"]`).getByTestId("agent-open").click();
    await page.getByTestId("agent-larger").click();
    await expect(page).toHaveURL(url(`kb1?beside=kb2&agent=kb1/wf_00000001-aaa/${agent}`));
    await expect(larger).toBeVisible();
    const { sockets } = t.tap.kb2;

    await pane(page, "kb2").getByTestId("kb-term-close").click();
    await expect(page).toHaveURL(url(`kb1?agent=kb1/wf_00000001-aaa/${agent}`));
    await expectSides(page, { kb1: null });
    await expect(larger).toBeVisible();
    await page.goBack();
    await expect(page).toHaveURL(url("kb1"));
    await expect(larger).toHaveCount(0);
    await expectSides(page, { kb1: null });
    expect(t.tap.kb1).toMatchObject({ sockets: 1, closes: [] });
    expect(t.tap.kb2.sockets).toBe(sockets);
  });

  test("Swap sides trades the columns and keeps every element and connection", async ({ page }) => {
    const t = await terminals(page, ["kb1", "kb2"]);
    await openTwo(page);
    const [one, two] = [await nodesOf(page, "kb1"), await nodesOf(page, "kb2")];

    await pressMore(page, "kb1", "kb-term-more-swap");
    await expect(page).toHaveURL(url("kb2?beside=kb1"));
    await expectSides(page, { kb1: "right", kb2: "left" });
    const at = async (id: string): Promise<number> => (await pane(page, id).boundingBox())!.x;
    expect(await at("kb2"), "kb2 is drawn on the left").toBeLessThan(await at("kb1"));
    await expectSameNodes(page, "kb1", one);
    await expectSameNodes(page, "kb2", two);
    expect([t.tap.kb1.sockets, t.tap.kb2.sockets]).toEqual([1, 1]);
  });

  test("Shift+F6 in a terminal moves the keyboard to the other one and types nothing", async ({ page }) => {
    const t = await terminals(page, ["kb1", "kb2"]);
    await openTwo(page);
    await keyboardOf(page, "kb1").focus();

    await page.keyboard.press("Shift+F6");
    await expect(keyboardOf(page, "kb2")).toBeFocused();
    await expectActive(page, "kb2");
    await page.keyboard.type("b");
    await page.keyboard.press("Shift+F6");
    await expect(keyboardOf(page, "kb1")).toBeFocused();
    await expectActive(page, "kb1");
    await page.keyboard.type("a");

    // A byte of the chord would stand before the letter on the same connection.
    await expect.poll(() => typedInto(t.tap.kb1)).toBe("a");
    await expect.poll(() => typedInto(t.tap.kb2)).toBe("b");
  });

  for (const elsewhere of [false, true]) {
    test(`Shift+F6 to a terminal that reconnects: no terminal has the keyboard; live again, it ${elsewhere ? "leaves the focus where it was put" : "gets it"}`, async ({ page }) => {
      const t = await terminals(page, ["kb1", "kb2"]);
      await openTwo(page);
      await keyboardOf(page, "kb1").focus();
      const tickets = await holdTickets(page, "kb2");
      t.tap.kb2.dropNow();
      await expect.poll(tickets.asked, { timeout: SLOW, message: "kb2 asks for a new connection" }).toBe(1);
      const stream = pane(page, "kb2").locator("[data-kb-term]");
      await expect(stream).toHaveAttribute("data-kb-term-phase", "reconnecting");

      // From here to `release` less than the five seconds a terminal is waited for.
      await page.keyboard.press("Shift+F6");
      await expectActive(page, "kb2");
      await expect(page.locator(".xterm-helper-textarea:focus")).toHaveCount(0);
      await page.keyboard.type("a");
      const divider = page.getByTestId("split-divider");
      if (elsewhere) await divider.focus();
      tickets.release();

      await expect(stream).toHaveAttribute("data-kb-term-phase", "live", { timeout: SLOW });
      await expectFitted(page, "kb2");
      await expect(elsewhere ? divider : keyboardOf(page, "kb2")).toBeFocused();
      await page.keyboard.type("b");
      // A letter that had reached the left terminal would stand before this one on its connection.
      await keyboardOf(page, "kb1").focus();
      await page.keyboard.type("z");
      await expect.poll(() => typedInto(t.tap.kb1)).toBe("z");
      expect(typedInto(t.tap.kb2)).toBe(elsewhere ? "" : "b");
    });
  }

  for (const how of ["browser", "window"] as const) {
    const by = how === "browser" ? "the browser's own" : "over the window";

    test(`Shift+F6 in full screen (${by}): the other one covers the window and has the keyboard; one take for each box that changed`, async ({ page }) => {
      await fullScreenBy(page, how);
      const t = await terminals(page, ["kb1", "kb2"]);
      await openTwo(page);
      const [n1, n2] = [takes(t, "kb1").length, takes(t, "kb2").length];

      await pressMore(page, "kb1", "kb-term-more-fullscreen");
      await expectFull(page, "kb1", how);
      await expectTakes(page, t, "kb1", n1 + 1);
      await pane(page, "kb1").locator(".xterm-screen").click();
      await expect(keyboardOf(page, "kb1")).toBeFocused();

      await page.keyboard.press("Shift+F6");
      await expectFull(page, "kb2", how);
      await expect(pane(page, "kb1")).toHaveAttribute("inert", "");
      await expectActive(page, "kb2");
      await expect(keyboardOf(page, "kb2")).toBeFocused();
      await page.keyboard.type("b");
      await expect.poll(() => typedInto(t.tap.kb2)).toBe("b");
      expect(typedInto(t.tap.kb1)).toBe("");
      await expectTakes(page, t, "kb2", n2 + 1);
      expect(takes(t, "kb1"), "the covered one takes nothing").toHaveLength(n1 + 1);

      // The key ends it from inside the terminal: both are back, each with one take for the box it has again.
      await page.keyboard.press("Shift+F11");
      await expectNotFull(page);
      await expect(pane(page, "kb1")).not.toHaveAttribute("inert", "");
      await expectTakes(page, t, "kb1", n1 + 2);
      await expectTakes(page, t, "kb2", n2 + 2);
      expect(typedInto(t.tap.kb2)).toBe("b");
    });

    test(`one that was never on screen in full screen keeps its grid (${by})`, async ({ page }) => {
      await fullScreenBy(page, how);
      const t = await terminals(page, ["kb1", "kb2"]);
      await openTwo(page);
      const [n1, n2] = [takes(t, "kb1").length, takes(t, "kb2").length];
      await keyboardOf(page, "kb1").focus();
      await page.keyboard.press("Shift+F11");
      await expectFull(page, "kb1", how);
      await expectTakes(page, t, "kb1", n1 + 1);
      await page.keyboard.press("Shift+F11");
      await expectNotFull(page);
      await expectTakes(page, t, "kb1", n1 + 2);
      await expectFitted(page, "kb2");
      expect(takes(t, "kb2"), "takes of kb2").toHaveLength(n2);
    });

    test(`the conversation in the terminal's place, both ways, and the next terminal stay in full screen (${by})`, async ({ page }) => {
      await fullScreenBy(page, how);
      const t = await terminals(page, ["kb1", "kb2"]);
      await mockView(page, 12);
      await page.goto(url("kb1"));
      await expectFitted(page, "kb1");
      const n = takes(t, "kb1").length;
      await keyboardOf(page, "kb1").focus();
      await page.keyboard.press("Shift+F11");
      await expectFull(page, "kb1", how);
      await expectTakes(page, t, "kb1", n + 1);

      await pressMore(page, "kb1", "kb-term-conversation-only");
      await expect(pane(page, "kb1").locator(READER)).toBeVisible({ timeout: SLOW });
      await expect(pane(page, "kb1").locator('[data-kb-alone="desktop"]')).toHaveCount(1);
      await expectFull(page, "kb1", how);
      await pane(page, "kb1").getByTestId("convpanel-show-terminal").click();
      await expectFitted(page, "kb1");
      await expectFull(page, "kb1", how);
      expect(takes(t, "kb1"), "the switch and back take no grid").toHaveLength(n + 1);

      await keyboardOf(page, "kb1").focus();
      await page.keyboard.press("Alt+ArrowDown");
      await expect(page).toHaveURL(url("kb2"));
      await expectFull(page, "kb2", how);
      await expectTakes(page, t, "kb2", 1);
    });

    test(`closing one of two keeps full screen, closing the last one ends it (${by})`, async ({ page }) => {
      await fullScreenBy(page, how);
      await terminals(page, ["kb1", "kb2"]);
      await openTwo(page);
      await pressMore(page, "kb1", "kb-term-more-fullscreen");
      await expectFull(page, "kb1", how);
      await pressMore(page, "kb1", "kb-term-more-close");
      await expect(page).toHaveURL(url("kb2"));
      await expectFull(page, "kb2", how);
      await expectFitted(page, "kb2");
      await pressMore(page, "kb2", "kb-term-more-close");
      await expect(panes(page)).toHaveCount(0);
      await expectNotFull(page);
    });

    test(`Open beside and leaving the terminal pages end it (${by})`, async ({ page }) => {
      await fullScreenBy(page, how);
      await terminals(page, ["kb1", "kb2"]);
      await page.goto(url("kb1"));
      await expectFitted(page, "kb1");
      await pressMore(page, "kb1", "kb-term-more-fullscreen");
      await expectFull(page, "kb1", how);
      await pane(page, "kb1").getByTestId("kb-term-switcher-btn").click();
      await page.locator('[data-testid="kb-term-switcher-row"][data-term="kb2"]').click({ modifiers: ["Shift"] });
      await expect(page).toHaveURL(url("kb1?beside=kb2"));
      await expectNotFull(page);
      await expect(pane(page, "kb1")).not.toHaveAttribute("inert", "");

      await keyboardOf(page, "kb1").focus();
      await page.keyboard.press("Shift+F11");
      await expectFull(page, "kb1", how);
      await page.goBack();
      await expect(page).toHaveURL(url("kb1"));
      await expectFull(page, "kb1", how);
      await page.evaluate(() => {
        window.history.pushState(null, "", "/sessions");
        window.dispatchEvent(new PopStateEvent("popstate", { state: null }));
      });
      await expect(panes(page)).toHaveCount(0);
      await expectNotFull(page);
    });
  }

  test("full screen: the bar is 26 px with the way out in words, and More has what it does not show", async ({ page }) => {
    await fullScreenBy(page, "window");
    const t = await terminals(page, ["kb1", "kb2"]);
    await page.goto(url("kb1"));
    await expectFitted(page, "kb1");
    const bar = pane(page, "kb1").getByTestId("kb-term-bar");
    expect((await bar.boundingBox())!.height, "outside full screen").toBe(28);
    await pressMore(page, "kb1", "kb-term-more-fullscreen");
    await expectFull(page, "kb1", "window");
    await expectFitted(page, "kb1");

    const box = (await bar.boundingBox())!;
    expect([box.y, box.height]).toEqual([0, 26]);
    // The terminal starts right under it.
    expect((await pane(page, "kb1").locator("[data-kb-term]").boundingBox())!.y).toBe(26);
    const buttons = bar.locator("button:visible");
    expect(await buttons.count()).toBeGreaterThan(3);
    const small = await buttons.evaluateAll((els) =>
      els.filter((el) => el.getBoundingClientRect().height < 24 || el.getBoundingClientRect().width < 24).map((el) => el.outerHTML.slice(0, 120)),
    );
    expect(small, "every button is a target of 24 px").toEqual([]);
    const exit = bar.getByRole("button", { name: "Exit full screen", exact: true });
    await expect(exit).toBeVisible();
    await expect(exit.getByText("Exit", { exact: true })).toBeVisible();
    // This terminal has no name yet: its harness heads the bar, and what the slim bar leaves out is in its tooltip.
    const head = bar.getByRole("heading", { level: 1 });
    await expect(head).toHaveAttribute("data-testid", "kb-term-harness");
    await expect(head).toHaveAttribute("title", /folder /);
    await expect(bar.getByTestId("kb-term-project")).toHaveCount(0);
    await expect(bar.getByTestId("kb-term-close")).toHaveCount(0);

    await bar.getByTestId("kb-term-more").click();
    const menu = page.locator(TERM_MORE_MENU);
    for (const row of ["fit", "font-down", "font-up", "commands", "hide-bar", "close"]) {
      await expect(menu.getByTestId(`kb-term-more-${row}`), row).toBeVisible();
    }
    await expect(menu.getByTestId("kb-term-more-hide-bar")).toHaveAttribute("aria-checked", "false");
    await page.keyboard.press("Escape");

    t.asking.add("kb1");
    await expect(bar.locator(".kb-term__state")).toHaveAttribute("data-mark", "needs", { timeout: SLOW });
    await expect(bar.locator(".kb-term__state")).toContainText("needs you");

    await exit.click();
    await expectNotFull(page);
    await expect(bar.getByTestId("kb-term-close")).toBeVisible();
  });

  test("Hide bar: one take, then the bar comes over the text for the pointer and for F6 and the grid never changes", async ({ page }) => {
    await fullScreenBy(page, "window");
    const t = await terminals(page, ["kb1", "kb2"]);
    await page.goto(url("kb1"));
    await expectFitted(page, "kb1");
    await pressMore(page, "kb1", "kb-term-more-fullscreen");
    await expectFull(page, "kb1", "window");
    await expectFitted(page, "kb1");
    const before = takes(t, "kb1").length;

    const bar = pane(page, "kb1").getByTestId("kb-term-bar");
    const host = pane(page, "kb1").locator("[data-kb-term]");
    await pressMore(page, "kb1", "kb-term-more-hide-bar");
    await page.mouse.move(600, 400);
    await keyboardOf(page, "kb1").focus();
    await expect(bar).toHaveAttribute("data-hide", "away");
    // First: it is gone after a few seconds.
    await expect(pane(page, "kb1").getByTestId("kb-term-bar-hint")).toContainText("Shift+F11 leaves full screen.");
    await expectTakes(page, t, "kb1", before + 1);
    const alone = (await host.boundingBox())!;
    expect(alone.y, "the terminal has the bar's room").toBe(0);

    // Text selected up to the first row is no wish for the bar.
    await page.mouse.move(400, 200);
    await page.mouse.down();
    await page.mouse.move(400, 60, { steps: 5 });
    await page.mouse.move(400, 1, { steps: 5 });
    await page.waitForTimeout(500);
    await expect(bar).toHaveAttribute("data-hide", "away");
    await page.mouse.up();
    await page.mouse.move(600, 400);

    await page.mouse.move(600, 1);
    await expect(bar).toHaveAttribute("data-hide", "shown");
    await expect.poll(async () => (await bar.boundingBox())!.y).toBe(0);
    expect(await host.boundingBox(), "nothing moves under it").toEqual(alone);
    await page.mouse.move(600, 400);
    await expect(bar).toHaveAttribute("data-hide", "away");

    await keyboardOf(page, "kb1").focus();
    await page.keyboard.press("F6");
    await expect(bar).toHaveAttribute("data-hide", "shown");
    expect(await bar.evaluate((el) => el.contains(document.activeElement)), "the keyboard is in the bar").toBe(true);
    await page.keyboard.press("F6");
    await expect(keyboardOf(page, "kb1")).toBeFocused();
    await expect(bar).toHaveAttribute("data-hide", "away");

    t.asking.add("kb1");
    const notice = pane(page, "kb1").getByTestId("kb-term-bar-notice");
    await expect(notice).toHaveText("needs you", { timeout: SLOW });
    await expect(notice).toBeInViewport();
    expect(takes(t, "kb1"), "only the setting itself took the grid").toHaveLength(before + 1);
    expect(typedInto(t.tap.kb1), "neither key was typed").toBe("");

    await page.keyboard.press("Shift+F11");
    await expectNotFull(page);
    await expect(bar).not.toHaveAttribute("data-hide");
    await expect(bar).toBeInViewport();
    // Remembered: the next full screen begins without the bar.
    await page.keyboard.press("Shift+F11");
    await expectFull(page, "kb1", "window");
    await expect(bar).toHaveAttribute("data-hide", "away");
  });

  test("Larger text in one terminal: both follow, one take each", async ({ page }) => {
    const t = await terminals(page, ["kb1", "kb2"]);
    await openTwo(page);
    const [n1, n2] = [takes(t, "kb1").length, takes(t, "kb2").length];
    await pressMore(page, "kb1", "kb-term-more-font-up");
    await expectTakes(page, t, "kb1", n1 + 1, 15);
    await expectTakes(page, t, "kb2", n2 + 1, 15);
    expect(takes(t, "kb1"), "takes of kb1 after the other one's").toHaveLength(n1 + 1);
  });

  test("the Conversation view in its pane leaves the other one alone; full screen makes it inert until it ends", async ({ page }) => {
    const t = await withConversation(page);
    await openTwo(page);
    const other = pane(page, "kb2");
    const two = await nodesOf(page, "kb2");
    const box = await other.boundingBox();
    const before = takes(t, "kb2").length;

    await openConversation(page);
    await expect(page.locator(READER)).toHaveCount(1);
    await expect(other).not.toHaveAttribute("inert", "");
    expect(await other.boundingBox()).toEqual(box);

    const full = pane(page, "kb1").getByTestId("convview-full");
    await full.click();
    await expect(pane(page, "kb1").locator(PANEL)).toHaveAttribute("data-kb-reader", "full");
    await expect(other).toHaveAttribute("inert", "");
    await expect(pane(page, "kb1")).not.toHaveAttribute("inert", "");

    await full.click();
    await expect(pane(page, "kb1").locator(PANEL)).toHaveAttribute("data-kb-reader", "pane");
    await expect(other).not.toHaveAttribute("inert", "");
    expect(await other.boundingBox()).toEqual(box);
    await expectFitted(page, "kb2");
    await expectSameNodes(page, "kb2", two);
    expect(takes(t, "kb2")).toHaveLength(before);
    expect(t.tap.kb2).toMatchObject({ sockets: 1, closes: [] });
  });

  test("Alt+N with text selected in the Conversation view: the answer goes to the terminal that asks, and only there", async ({ page }) => {
    const t = await withConversation(page);
    await openTwo(page);
    await openConversation(page);
    await asks(page, t, "kb2");
    const line = pane(page, "kb1").locator(READER).getByText(/^synthetic operator prompt number/).last();
    await line.scrollIntoViewIfNeeded();
    const word = await line.evaluate((el) => {
      const text = document.createTreeWalker(el, NodeFilter.SHOW_TEXT).nextNode()!;
      const range = document.createRange();
      range.setStart(text, 0);
      range.setEnd(text, "synthetic".length);
      const r = range.getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    });
    await page.mouse.dblclick(word.x, word.y);
    const held = await page.evaluate(
      (reader) => ({ text: window.getSelection()!.toString().trim(), inReader: document.activeElement?.closest(reader) !== null }),
      READER,
    );
    expect(held, "a word is selected and the keyboard is in the view").toEqual({ text: "synthetic", inReader: true });

    await page.keyboard.press("Alt+KeyN");
    await expectActive(page, "kb2");
    await page.keyboard.type("1");
    await expect.poll(() => typedInto(t.tap.kb2)).toBe("1");
    await expectActive(page, "kb2");
    // Sent after the answer, so an answer that had also gone to the left terminal would be here by now.
    await page.keyboard.type("2");
    await expect.poll(() => typedInto(t.tap.kb2)).toBe("12");
    expect(typedInto(t.tap.kb1)).toBe("");
    await expectActive(page, "kb2");
  });

  test("Shift+F6 to a terminal that has ended: what is typed goes nowhere, and the way back works later too", async ({ page }) => {
    await page.clock.install();
    const t = await terminals(page, ["kb1", "kb2"], { kb2: { exitCode: 0 } });
    await page.goto(url("kb1?beside=kb2"));
    await expectSides(page, { kb1: "left", kb2: "right" });
    await expectFitted(page, "kb1");
    await expect(pane(page, "kb2").locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "ended", { timeout: SLOW });
    await keyboardOf(page, "kb1").focus();

    await page.keyboard.press("Shift+F6");
    await expectActive(page, "kb2");
    await expect(pane(page, "kb2"), "the frame stands for the terminal").toBeFocused();
    // `f` is the page's hint mode, `g s` goes to the sessions and `?` is the help sheet.
    await page.keyboard.type("fix logs?");
    await expect(page.locator('.kb-hints, .kb-chord, [class*="kbc-kbdhelp"]')).toHaveCount(0);
    await expect(pane(page, "kb2")).toBeFocused();
    await expect(page).toHaveURL(url("kb1?beside=kb2"));

    // Past the time a terminal that was asked for is waited for.
    await page.clock.fastForward(6_000);
    await page.keyboard.press("Shift+F6");
    await expectActive(page, "kb1");
    await expect(keyboardOf(page, "kb1")).toBeFocused();
    await page.keyboard.type("z");
    await expect.poll(() => typedInto(t.tap.kb1)).toBe("z");
    expect(typedInto(t.tap.kb2)).toBe("");
  });

  test("the command palette says which terminal it types into, and Alt+N does not change that under it", async ({ page }) => {
    const t = await terminals(page, ["kb1", "kb2"]);
    await oneCommand(page);
    await openTwo(page);
    await asks(page, t, "kb2");
    await keyboardOf(page, "kb1").focus();
    const name = (await pane(page, "kb1").getAttribute("aria-label"))!.replace("Left terminal: ", "");

    await page.keyboard.press("Alt+KeyK");
    const palette = page.getByTestId("kb-cmdp-dialog");
    await expect(palette).toBeVisible();
    await expect(palette.getByTestId("kb-cmdp-to")).toHaveText(`To the left terminal: ${name}`);
    await page.keyboard.press("Alt+KeyN");
    await expect(palette).toBeVisible();
    await expect(palette.getByTestId("kb-cmdp-to")).toHaveText(`To the left terminal: ${name}`);
    await expectActive(page, "kb1");

    await palette.getByTestId("kb-cmdp-row").filter({ hasText: COMMAND }).click();
    await expect.poll(() => pasted(t, "kb1")).toEqual([COMMAND]);
    expect(pasted(t, "kb2")).toEqual([]);
    await expect(palette).toHaveCount(0);
    // The same chord with no palette open: there was somewhere to go.
    await expect(keyboardOf(page, "kb1")).toBeFocused();
    await page.keyboard.press("Alt+KeyN");
    await expectActive(page, "kb2");
  });

  test("a window too narrow for two shows one under two buttons; with room both are back, one take each", async ({ page }) => {
    await stored(page, "kb-term-font", "22");
    await page.setViewportSize({ width: 1000, height: 800 });
    const t = await terminals(page, ["kb1", "kb2"]);
    await page.goto(url("kb1?beside=kb2"));
    await expectSides(page, { kb1: null });
    await expect(page.getByTestId("split-switch").getByRole("button")).toHaveCount(2);
    await expect(page.locator('[data-testid="split-switch-side"][data-term="kb1"]')).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator('[data-testid="split-switch-side"][data-term="kb2"]')).toHaveAttribute("aria-pressed", "false");
    await expectFitted(page, "kb1", 22);
    expect(t.tap.kb2.sockets, "the one that is not shown is not connected").toBe(0);
    const before = takes(t, "kb1").length;

    await page.setViewportSize({ width: 1440, height: 800 });
    await expectSides(page, { kb1: "left", kb2: "right" });
    await expect(page.getByTestId("split-switch")).toHaveCount(0);
    await expectTakes(page, t, "kb1", before + 1, 22);
    await expectTakes(page, t, "kb2", 1, 22);
    expect(t.tap.kb1.sockets).toBe(1);
  });

  for (const [beside, why] of [
    ["kb1", "This link names the same terminal twice, so it is open once."],
    ["nope", "The other terminal was not found. It may have ended."],
  ] as const) {
    test(`?beside=${beside}: one terminal and the reason; Dismiss cleans the address`, async ({ page }) => {
      const t = await terminals(page, ["kb1", "kb2"]);
      await page.goto(url(`kb1?beside=${beside}`));
      const problem = page.getByTestId("split-problem");
      await expect(problem).toContainText(why, { timeout: SLOW });
      await expectSides(page, { kb1: null });
      await expect(page.getByTestId("split-switch")).toHaveCount(0);
      await expectFitted(page, "kb1");
      const alone = await nodesOf(page, "kb1");

      await problem.getByRole("button", { name: "Dismiss" }).click();
      await expect(page).toHaveURL(url("kb1"));
      await expect(problem).toHaveCount(0);
      await expectSameNodes(page, "kb1", alone);
      expect(t.tap.kb1.sockets).toBe(1);
    });
  }

  test("down to a phone's width and back, the left terminal keeps its connection", async ({ page }) => {
    const t = await terminals(page, ["kb1", "kb2"]);
    await openTwo(page);

    await page.setViewportSize({ width: 800, height: 800 });
    await expect(page.getByTestId("term-shell")).toHaveAttribute("data-kb-term-layout", "phone");
    await expectSides(page, { kb1: null });

    await page.setViewportSize({ width: 1440, height: 800 });
    await expect(page.getByTestId("term-shell")).toHaveAttribute("data-kb-term-layout", "desktop");
    await expectSides(page, { kb1: "left", kb2: "right" });
    await expectFitted(page, "kb1");
    await expect(pane(page, "kb1").locator("[data-kb-term]")).toHaveAttribute("data-kb-term-resets", "1");
    expect(t.tap.kb1).toMatchObject({ sockets: 1, closes: [] });
  });

  test("a question in the inactive pane stands in that pane and raises no toast", async ({ page }) => {
    const t = await terminals(page, ["kb1", "kb2", "kb3"]);
    await openTwo(page);
    await expectActive(page, "kb1");
    // The page knows that nobody asks: a question is news from here on.
    await expect(page.locator('[data-testid="switch-row"][data-term="kb3"]')).toHaveAttribute("data-run", "working", { timeout: SLOW });

    // The same read says that a terminal that is not on the page asks too: that one raises the only toast.
    t.asking.add("kb2");
    t.asking.add("kb3");
    const toasts = page.locator(".kb-toast", { hasText: "needs you" });
    await expect(toasts).toHaveCount(1, { timeout: SLOW });
    await expect(toasts).toContainText("kb3");
    await expect(pane(page, "kb2").getByTestId("needs-you")).toBeVisible();
    await expect(page.getByTestId("needs-you"), "in no other place").toHaveCount(1);
    await expectActive(page, "kb1");
  });

  for (const how of ["browser", "window"] as const) {
    test(`a question behind the other one's full screen (${how}) raises a toast that can be seen and pressed; its Go puts that one over the window`, async ({ page }) => {
      await fullScreenBy(page, how);
      const t = await terminals(page, ["kb1", "kb2"]);
      await openTwo(page);
      await expect(page.locator('[data-testid="switch-row"][data-term="kb2"]')).toHaveAttribute("data-run", "working", { timeout: SLOW });
      await pressMore(page, "kb1", "kb-term-more-fullscreen");
      await expectFull(page, "kb1", how);
      await expect(pane(page, "kb2")).toHaveAttribute("inert", "");

      t.asking.add("kb2");
      const toast = page.locator(".kb-toast", { hasText: "needs you" });
      await expect(toast).toHaveCount(1, { timeout: SLOW });
      await expect(toast).toContainText("kb2");
      await toast.getByRole("button", { name: "Go", exact: true }).click();
      await expectFull(page, "kb2", how);
      await expectActive(page, "kb2");
      await expect(page).toHaveURL(url("kb1?beside=kb2"));
      // Out of it the pane says what is asked.
      await keyboardOf(page, "kb2").focus();
      await page.keyboard.press("Shift+F11");
      await expectNotFull(page);
      await expectSides(page, { kb1: "left", kb2: "right" });
      await expect(pane(page, "kb2").getByTestId("needs-you")).toBeVisible();
    });
  }

  test("half an entry for the queue waits for its own terminal and is not shown under the other one", async ({ page }) => {
    await page.setViewportSize({ width: 1920, height: 900 });
    await stored(page, "kb-term-rail-tab", "now");
    await terminals(page, ["kb1", "kb2"]);
    // One project, so one queue: only the terminal tells the two texts apart.
    await page.route(new RegExp(`/api/sessions/${SID}[^/]*$`), (route) =>
      route.fulfill({
        json: {
          session_id: new URL(route.request().url()).pathname.split("/").at(-1),
          kb: "mem",
          source_relative: "sessions/synthetic-split.html",
          project_slug: "demo",
        },
      }),
    );
    await page.route("**/api/term-prompts/demo", (route) => route.fulfill({ json: { project: "demo", rev: 0, items: [] } }));
    await openTwo(page);
    const shell = page.getByTestId("term-shell");
    const entry = page.getByTestId("queue-input");
    await expect(shell).toHaveAttribute("data-term", "kb1");
    await entry.fill("half an entry");

    await pane(page, "kb2").locator(".xterm-screen").click();
    await expect(shell).toHaveAttribute("data-term", "kb2");
    await expect(entry).toHaveValue("");

    await pane(page, "kb1").locator(".xterm-screen").click();
    await expect(shell).toHaveAttribute("data-term", "kb1");
    await expect(entry).toHaveValue("half an entry");
  });

  test("a command from the title bar and an End go to the active terminal only", async ({ page }) => {
    // The right panel had a Commands tab once: a browser that still has it stored gets Conversation.
    await page.setViewportSize({ width: 1920, height: 900 });
    await stored(page, "kb-term-rail-tab", "commands");
    const t = await terminals(page, ["kb1", "kb2"]);
    await oneCommand(page);
    await openTwo(page);
    const shell = page.getByTestId("term-shell");
    const command = page.getByTestId("kb-cmdp-row").filter({ hasText: COMMAND });
    await expect(shell).toHaveAttribute("data-term", "kb1");
    await expect(page.getByTestId("term-tab-conversation")).toHaveAttribute("aria-selected", "true");
    await expect(page.getByTestId("term-tab-commands")).toHaveCount(0);
    await pressMore(page, "kb1", "kb-term-more-commands");
    await command.click();
    await expect.poll(() => pasted(t, "kb1")).toEqual([COMMAND]);
    expect(pasted(t, "kb2")).toEqual([]);

    await pane(page, "kb2").locator(".xterm-screen").click();
    await expect(shell).toHaveAttribute("data-term", "kb2");
    await pressMore(page, "kb2", "kb-term-more-commands");
    await command.click();
    await expect.poll(() => pasted(t, "kb2")).toEqual([COMMAND]);
    expect(pasted(t, "kb1")).toEqual([COMMAND]);

    await pressMore(page, "kb2", "kb-term-end");
    await page.getByRole("dialog").getByRole("button", { name: "End terminal" }).click();
    await expect.poll(() => t.kills).toEqual(["kb2"]);
  });
});
