import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal } from "./fixtures/fake-tap.mjs";

// A named group or a project as an app of its own on a phone: what the browser is told it is, and that everything in it
// stays under its path. The daemon of the suite has no terminal tier, so the lists, the manifest and the icon are faked
// here; what the daemon puts in the manifest is tested beside `window_app.rs`. The page itself is the daemon's. CHROMIUM only.

const AT = 1760000000;
const G = "g_0123456789ab";
const HOME = `/w/g/${G}/`;
const MANIFEST = `/api/windows/g/${G}/manifest.webmanifest`;

function row(id: string, at: number, project: string, o: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id,
    harness: at % 2 === 0 ? "claude" : "omp",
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

interface Daemon {
  rows: Record<string, unknown>[];
  groups: Record<string, unknown>[];
}
async function open(page: Page, s: Partial<Daemon> = {}): Promise<void> {
  const rows = s.rows ?? [row("a-1", 1, "alpha"), row("a-2", 2, "alpha", inFonts), row("b-1", 3, "beta", inFonts)];
  const groups = s.groups ?? [{ id: G, name: "Fonts", created_unix: AT, used_unix: AT, kept: true, heading: true }];
  await page.setViewportSize({ width: 412, height: 915 });
  await installFakeTerminal(page, { total: 10, seedLines: 10 });
  await page.route("**/api/terms", (route) =>
    route.request().method() === "GET" ? route.fulfill({ json: { terms: rows } }) : route.fallback(),
  );
  await page.route(/\/api\/groups(\?.*)?$/, (route) => route.fulfill({ json: { rev: 1, groups } }));
  await page.route(`**${MANIFEST}`, (route) =>
    route.fulfill({
      contentType: "application/manifest+json",
      body: JSON.stringify({
        id: HOME,
        start_url: `${HOME}terminals`,
        scope: HOME,
        name: "Fonts",
        short_name: "Fonts",
        display: "standalone",
        icons: [{ src: "/icon-192.png", sizes: "192x192", type: "image/png", purpose: "any" }],
      }),
    }),
  );
}

const listed = (page: Page) => page.getByTestId("hub-row");

test("the browser takes the window of a group for an app of its own, and kb itself stays what it is", async ({ page }) => {
  await open(page);
  const link = async (path: string): Promise<string | undefined> => {
    const html = await (await page.request.get(BASE + path)).text();
    return /<link rel="manifest" href="([^"]+)" crossorigin="use-credentials"/.exec(html)?.[1];
  };
  expect(await link(`${HOME}terminals`)).toBe(MANIFEST);
  expect(await link(`${HOME}a/notes/some.page.html`)).toBe(MANIFEST);
  expect(await link("/w/p/my%20site.it/terminals")).toBe("/api/windows/p/my%20site.it/manifest.webmanifest");
  for (const path of ["/", "/terminals", `/w/g/${G}`, "/w/p/alpha"]) expect(await link(path), path).toBe("/manifest.webmanifest");

  await page.goto(`${BASE}${HOME}terminals`);
  await expect(listed(page)).toHaveCount(2, { timeout: 20_000 });
  const cdp = await page.context().newCDPSession(page);
  // What the browser itself read. Whether it would install it is not known to the browser of the suite, which has no apps.
  const read = await cdp.send("Page.getAppManifest");
  expect(read.url).toBe(BASE + MANIFEST);
  expect(read.errors).toEqual([]);
  expect(JSON.parse(read.data ?? "{}").scope).toBe(HOME);
});

test("everything stays in it: a terminal, another page of kb, Back and a reload", async ({ page }) => {
  await open(page);
  await page.goto(`${BASE}${HOME}terminals`);
  await expect(listed(page)).toHaveCount(2, { timeout: 20_000 });
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Fonts");
  await expect(page).toHaveTitle(/^Fonts: /);
  await expect(page.getByTestId("phone-app-note")).toContainText("Add to Home screen");
  // No filter leads to another project.
  await expect(page.getByTestId("hub-chip").filter({ hasText: /alpha|beta|Fonts/ })).toHaveCount(0);

  await page.locator('[data-testid="hub-row"][data-term="b-1"]').click();
  await expect(page).toHaveURL(new RegExp(`${HOME}terminals/b-1`));
  await expect(page.getByRole("heading", { name: "Terminal b-1" })).toBeVisible({ timeout: 20_000 });
  await page.goBack();
  await expect(listed(page)).toHaveCount(2);

  await page.locator('[data-kb-tab="library"]').click();
  await expect(page).toHaveURL(new RegExp(`${HOME}(\\?|$)`));
  await page.reload();
  await expect(page).toHaveURL(new RegExp(`${HOME}(\\?|$)`));
  await page.locator('[data-kb-tab="terminals"]').click();
  await expect(listed(page)).toHaveCount(2);
  expect(new URL(page.url()).pathname).toBe(`${HOME}terminals`);
});

test("the menus of a group and of a project lead there on a phone, and Back leads out again", async ({ page }) => {
  await open(page);
  await page.goto(`${BASE}/terminals`);
  await expect(listed(page)).toHaveCount(3, { timeout: 20_000 });
  // A project by its chip, then the menu of the page.
  await page.getByTestId("hub-chip").filter({ hasText: "alpha" }).click();
  await expect(listed(page)).toHaveCount(2);
  await page.getByTestId("hub-menu").click();
  await page.getByTestId("put-on-phone").click();
  await expect(page).toHaveURL(`${BASE}/w/p/alpha/terminals`);
  await expect(listed(page)).toHaveCount(2, { timeout: 20_000 });
  await page.goto(`${BASE}/terminals`);
  await expect(listed(page)).toHaveCount(3, { timeout: 20_000 });
  await page.getByTestId("group-menu").click();
  await page.getByTestId("put-on-phone").click();
  await expect(page).toHaveURL(`${BASE}${HOME}terminals`);
  await expect(listed(page)).toHaveCount(2, { timeout: 20_000 });
  await page.goBack();
  await expect(page).toHaveURL(`${BASE}/terminals`);
  await expect(listed(page)).toHaveCount(3, { timeout: 20_000 });
});

for (const [what, groups, says] of [
  ["closed", [{ id: G, name: "Fonts", created_unix: AT, used_unix: AT, closed_unix: AT + 9, kept: true, heading: true }], "The group Fonts is closed."],
  ["gone", [], "This group is not here."],
] as const) {
  test(`a group that is ${what}: the app says so and leads to all terminals`, async ({ page }) => {
    await open(page, { rows: [row("a-1", 1, "alpha")], groups: [...groups] });
    await page.goto(`${BASE}${HOME}terminals`);
    const empty = page.getByTestId("hub-scope-empty");
    await expect(empty).toContainText(says, { timeout: 20_000 });
    await expect(page.getByTestId("phone-app-note")).toHaveCount(0);
    await empty.getByRole("button", { name: "Show everything" }).click();
    await expect(page).toHaveURL(`${BASE}/terminals`);
    await expect(listed(page)).toHaveCount(1, { timeout: 20_000 });
  });
}
