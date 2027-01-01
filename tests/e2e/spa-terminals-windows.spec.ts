import { test, expect, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal } from "./fixtures/fake-tap.mjs";

// A window of kb that is about one project or one named group: its address says it, everything in it stays inside, and
// another window beside it does not feel it. Two pages of one browser are two windows. The daemon of the suite has no
// terminal tier, so the list and the groups are faked here. CHROMIUM only.

const AT = 1760000000;
const G = "g_0123456789ab";
const FONTS = { id: G, name: "Fonts", created_unix: AT, used_unix: AT, kept: true, heading: true };

function row(id: string, at: number, project: string, o: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id,
    harness: "omp",
    cwd: `/synthetic/${project}`,
    project,
    started_unix: AT + at,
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
    session_id: `synthetic-${id}`,
    state: "working",
    blocked: false,
    label: `Terminal ${id}`,
    pinned: false,
    title: null,
    ...o,
  };
}
const inFonts = { group: G, group_name: "Fonts", group_by: "you", group_at_unix: AT };
const rows = (): Record<string, unknown>[] => [
  row("a-1", 1, "alpha"),
  row("a-2", 2, "alpha"),
  row("a-3", 3, "alpha", inFonts),
  row("b-1", 4, "beta", inFonts),
  row("b-2", 5, "beta"),
];

/** One daemon for both windows: what `s.rows` says is what each of them reads. */
async function open(page: Page, s: { rows: Record<string, unknown>[] }): Promise<void> {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.addInitScript(() => window.localStorage.setItem("kb-term-switch-open", "1"));
  await installFakeTerminal(page, { total: 10, seedLines: 10 });
  await page.route("**/api/terms", (route) =>
    route.request().method() === "GET" ? route.fulfill({ json: { terms: s.rows } }) : route.fallback(),
  );
  await page.route(/\/api\/groups(\?.*)?$/, (route) => route.fulfill({ json: { rev: 1, groups: [FONTS] } }));
}

const column = (page: Page): Locator => page.getByTestId("hub-switcher").getByTestId("switch-row");
const listed = (page: Page): Locator => page.getByTestId("hub-row");
const ids = (r: Locator): Promise<string[]> => r.evaluateAll((els) => els.map((e) => (e as HTMLElement).dataset.term ?? "").sort());
const settled = (page: Page): Promise<void> =>
  expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });

test("two windows: each keeps to its own, and a change in one leaves the other", async ({ page, context }) => {
  const s = { rows: rows() };
  await open(page, s);
  await page.goto(`${BASE}/terminals/a-1?project=alpha`);
  await settled(page);
  await expect(page).toHaveTitle(/^alpha: Terminal a-1/);
  expect(await ids(column(page))).toEqual(["a-1", "a-2", "a-3"]);
  // The keys go round inside.
  const seen: string[] = [];
  for (let i = 0; i < 3; i += 1) {
    const before = page.url();
    await page.keyboard.press("Alt+ArrowDown");
    await expect(page).not.toHaveURL(before);
    await settled(page);
    seen.push(new URL(page.url()).pathname.split("/")[2]);
    expect(new URL(page.url()).search).toBe("?project=alpha");
  }
  expect([...seen].sort()).toEqual(["a-1", "a-2", "a-3"]);

  const other = await context.newPage();
  await open(other, s);
  await other.goto(`${BASE}/terminals?group=${G}`);
  await expect(listed(other)).toHaveCount(2, { timeout: 20_000 });
  expect(await ids(listed(other))).toEqual(["a-3", "b-1"]);
  await expect(other).toHaveTitle(/^Fonts: Terminals/);

  // The first one goes to everything. The second one stays what it is, also after a reload.
  await page.goto(`${BASE}/terminals`);
  await expect(listed(page)).toHaveCount(5, { timeout: 20_000 });
  await expect(page).toHaveTitle(/^Terminals/);
  await listed(other).first().click();
  await expect(other).toHaveURL(new RegExp(`/terminals/[ab]-[13]\\?group=${G}$`));
  await settled(other);
  expect(await ids(column(other))).toEqual(["a-3", "b-1"]);
  await other.reload();
  await settled(other);
  expect(await ids(column(other))).toEqual(["a-3", "b-1"]);
  await expect(other).toHaveTitle(/^Fonts: Terminal /);
});

test("the address for a bookmark leads to the ordinary one, its last terminal opens there, and Back does not stop on it", async ({ page }) => {
  const s = { rows: rows() };
  await open(page, s);
  await page.goto(`${BASE}/search`);
  await page.goto(`${BASE}/w/p/alpha`);
  await expect(page).toHaveURL(`${BASE}/terminals?project=alpha`);
  await expect(listed(page)).toHaveCount(3, { timeout: 20_000 });
  await page.locator('[data-testid="hub-row"][data-term="a-2"]').click();
  await expect(page).toHaveURL(`${BASE}/terminals/a-2?project=alpha`);
  await settled(page);
  await page.goBack();
  await expect(page).toHaveURL(`${BASE}/terminals?project=alpha`);
  await expect(listed(page)).toHaveCount(3);
  await page.goBack();
  await expect(page).toHaveURL(`${BASE}/search`);

  // Another window of the same bookmark, as after a restart of the browser.
  const next = await page.context().newPage();
  await open(next, s);
  await next.goto(`${BASE}/w/p/alpha`);
  await expect(next).toHaveURL(`${BASE}/terminals/a-2?project=alpha`, { timeout: 20_000 });
  await settled(next);
  // From there the list is a list.
  await next.getByTestId("hub-rail-all").click();
  await expect(next).toHaveURL(`${BASE}/terminals?project=alpha`);
  await expect(listed(next)).toHaveCount(3);
});

test("a question counts in the title of its own window, and Alt+N shows who waits elsewhere", async ({ page }) => {
  const s = { rows: rows() };
  s.rows[4] = { ...s.rows[4], blocked: true };
  await open(page, s);
  await page.goto(`${BASE}/terminals/a-1?project=alpha`);
  await settled(page);
  await expect(page).toHaveTitle(/^alpha: Terminal a-1/);
  // Nobody of alpha waits: the list says who does, and nothing opened by itself.
  await page.keyboard.press("Alt+n");
  const list = page.getByTestId("kb-term-switcher-pop");
  await expect(list).toContainText("Elsewhere");
  await expect(list).toContainText("Terminal b-2");
  await expect(page).toHaveURL(`${BASE}/terminals/a-1?project=alpha`);
  await page.keyboard.press("Escape");
  await expect(list).toHaveCount(0);

  s.rows[1] = { ...s.rows[1], blocked: true };
  await page.reload();
  await expect(page).toHaveTitle(/^alpha: \(1\) Terminal a-1/, { timeout: 20_000 });
  await settled(page);
  await page.keyboard.press("Alt+n");
  await expect(page).toHaveURL(`${BASE}/terminals/a-2?project=alpha`);
});

test("the button at the head of the column changes the window, in every size of the column", async ({ page, context }) => {
  const s = { rows: rows() };
  await open(page, s);
  await page.goto(`${BASE}/terminals/a-3`);
  await settled(page);
  const button = page.getByTestId("hub-switcher").getByTestId("scope-choice");
  const entry = (key: string): Locator => page.locator(`[role="menuitem"][data-scope="${key}"]`);
  // From small to large, and everything in the button stays inside the column.
  for (const [name, key, want] of [
    ["Everything", "project:alpha", ["a-1", "a-2", "a-3"]],
    ["alpha", `group:${G}`, ["a-3", "b-1"]],
    ["Fonts", "", ["a-1", "a-2", "a-3", "b-1", "b-2"]],
  ] as const) {
    await expect(button).toHaveAccessibleName(`This window shows: ${name}`);
    const [b, c] = [(await button.boundingBox())!, (await page.getByTestId("hub-switcher").boundingBox())!];
    expect(b.x).toBeGreaterThanOrEqual(c.x);
    expect(b.x + b.width).toBeLessThanOrEqual(c.x + c.width);
    expect(await button.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
    await button.click();
    await entry(key).click();
    // The open terminal belongs to each of them, so it stays.
    const search = key === "" ? "" : `?${key.replace(":", "=")}`;
    await expect(page).toHaveURL(`${BASE}/terminals/a-3${search}`);
    await expect.poll(() => ids(column(page))).toEqual([...want]);
    await page.keyboard.press("Alt+Shift+J");
  }

  // Each of them is a link: another window of it, and this one stays.
  await button.click();
  const opened = context.waitForEvent("page");
  await entry("project:beta").click({ modifiers: ["ControlOrMeta"] });
  const next = await opened;
  await expect(next).toHaveURL(`${BASE}/terminals?project=beta`);
  await next.close();
  await expect(page).toHaveURL(`${BASE}/terminals/a-3`);
});

test("the foot of the column says who waits elsewhere; one that is opened from there leaves the window what it is", async ({ page }) => {
  const s = { rows: rows() };
  s.rows[4] = { ...s.rows[4], blocked: true };
  await open(page, s);
  await page.goto(`${BASE}/terminals/a-1?project=alpha`);
  await settled(page);
  const foot = page.getByTestId("column-foot");
  const line = foot.getByTestId("elsewhere-line");
  await expect(line).toHaveAccessibleName("Elsewhere: 1 needs you");
  await line.click();
  const list = page.getByTestId("kb-term-switcher-pop");
  await expect(list).toContainText("Terminal b-2");
  await list.locator('[data-testid="kb-term-switcher-row"][data-term="b-2"]').click();
  await expect(page).toHaveURL(`${BASE}/terminals/b-2?project=alpha`);
  await settled(page);
  expect(await ids(column(page))).toEqual(["a-1", "a-2", "a-3"]);
  // It is on the page, so nobody waits elsewhere; the line says where it belongs.
  await expect(line).toHaveCount(0);
  await foot.getByTestId("visitor-line").getByRole("link", { name: "Show beta" }).click();
  await expect(page).toHaveURL(`${BASE}/terminals/b-2?project=beta`);
  await expect.poll(() => ids(column(page))).toEqual(["b-1", "b-2"]);
  await expect(foot.getByTestId("visitor-line")).toHaveCount(0);
});
