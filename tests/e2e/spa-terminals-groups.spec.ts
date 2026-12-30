import { test, expect, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// Named groups on the Terminals page: a group is made from a terminal's menu, others are moved into it, a move is
// undone, and the group is closed only when nothing runs in it. The daemon of the suite has no terminal tier, so the
// list and the groups are faked here and keep what the page writes. CHROMIUM only, computer and phone.

const AT = 1760000000;
const LONG = "Forty characters is the longest name now"; // 40

interface Group {
  id: string;
  name: string;
  created_unix: number;
  used_unix: number;
  closed_unix?: number;
  kept: boolean;
  heading: boolean;
}

function row(id: string, o: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id,
    harness: "omp",
    cwd: "/synthetic/alpha",
    started_unix: AT,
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
    blocked: false,
    label: null,
    pinned: false,
    title: null,
    ...o,
  };
}

/** A daemon that keeps the groups. */
async function fakeGroups(page: Page): Promise<{ rows: Record<string, unknown>[]; groups: Group[] }> {
  const s = { rows: [row("t-1"), row("t-2", { cwd: "/synthetic/beta", started_unix: AT + 10 })], groups: [] as Group[] };
  const put = (term: string, g: Group | undefined): void => {
    const r = s.rows.find((x) => x.id === term);
    if (r === undefined) return;
    for (const k of Object.keys(r)) if (k.startsWith("group")) delete r[k];
    if (g !== undefined) Object.assign(r, { group: g.id, group_name: g.name, group_by: "you", group_at_unix: AT });
  };
  await page.route("**/api/terms", (route) =>
    route.request().method() === "GET" ? route.fulfill({ json: { terms: s.rows } }) : route.fallback(),
  );
  await page.route("**/api/terms/*/kill", (route) => {
    const id = new URL(route.request().url()).pathname.split("/")[3];
    s.rows = s.rows.filter((r) => r.id !== id);
    return route.fulfill({ json: {} });
  });
  await page.route(/\/api\/groups(\/[^?]*)?(\?.*)?$/, (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    if (req.method() === "GET") return route.fulfill({ json: { rev: 1, groups: s.groups } });
    const body = req.postDataJSON() as { name?: string; place?: { term: string }; term?: string; group?: string | null; open?: boolean };
    if (path === "/api/groups") {
      const g: Group = { id: `g${s.groups.length + 1}`, name: body.name ?? "", created_unix: AT, used_unix: AT, kept: false, heading: true };
      s.groups.push(g);
      if (body.place) put(body.place.term, g);
      return route.fulfill({ status: 201, json: { rev: 2, group: g } });
    }
    if (path === "/api/groups/place") {
      const g = s.groups.find((x) => x.id === body.group);
      put(String(body.term), g);
      return route.fulfill({ json: { rev: 2, group: g } });
    }
    const g = s.groups.find((x) => x.id === path.split("/").pop()) as Group;
    if (body.open === false) g.closed_unix = AT;
    const ended = s.rows.filter((r) => r.group === g.id && r.pane_dead === true).map((r) => r.id);
    return route.fulfill({ json: { rev: 2, group: g, ended } });
  });
  return s;
}

const item = (page: Page, id: string): Locator => page.locator(`[data-testid="hub-item"][data-term="${id}"]`);
const named = (page: Page, name: string): Locator => page.getByRole("region", { name: `Group ${name}`, exact: true });

async function openMove(page: Page, id: string): Promise<Locator> {
  await item(page, id).getByTestId("hub-actions-menu").click();
  await page.getByTestId("hub-act-move").click();
  const dialog = page.getByRole("dialog", { name: "Move to group" });
  await expect(dialog).toBeVisible();
  return dialog;
}

for (const vp of [
  { name: "computer", width: 1280, height: 720 },
  { name: "phone", width: 390, height: 844 },
]) {
  test.describe(`named groups (${vp.name})`, () => {
    test.use({ viewport: { width: vp.width, height: vp.height } });

    test("make one, move into it, undo, and close it when nothing runs in it", async ({ page }) => {
      await installFakeTerminal(page, { total: 10, seedLines: 10 });
      const s = await fakeGroups(page);
      await page.goto(`${BASE}/terminals`);
      await expect(page.getByTestId("hub-group")).toHaveCount(2, { timeout: 20_000 });

      // Make: the name is asked in the same window, and the terminal is in the group then.
      let dialog = await openMove(page, "t-1");
      await dialog.getByTestId("group-new").click();
      await dialog.getByRole("textbox", { name: "Name of the new group" }).fill(LONG);
      await dialog.getByRole("button", { name: "Make and move" }).click();
      await expect(dialog).toBeHidden();
      await expect(named(page, LONG).getByTestId("hub-item")).toHaveCount(1);
      await expect(named(page, LONG).getByTestId("hub-where")).toHaveText("alpha");
      // The longest name fits: the page does not scroll sideways, and the menu is still in the window.
      expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(0);
      const more = await named(page, LONG).getByTestId("group-menu").boundingBox();
      expect(more).not.toBeNull();
      expect(more!.x + more!.width).toBeLessThanOrEqual(vp.width);
      if (vp.name === "phone") expect(Math.min(more!.width, more!.height)).toBeGreaterThanOrEqual(44);

      // Move another one in, and take that back.
      dialog = await openMove(page, "t-2");
      await dialog.getByTestId("group-choice").click();
      await expect(named(page, LONG).getByTestId("hub-item")).toHaveCount(2);
      // The first move has an Undo of its own, above this one.
      await page.getByRole("button", { name: "Undo", exact: true }).last().click();
      await expect(named(page, LONG).getByTestId("hub-item")).toHaveCount(1);
      await expect(page.locator('[data-testid="hub-group"][data-project="beta"]')).toHaveCount(1);

      // Close: not while it runs.
      await named(page, LONG).getByTestId("group-menu").click();
      await page.getByTestId("group-menu-close").click();
      await expect(page.getByText("1 terminal still runs or waits here. End or move it first.")).toBeVisible();
      expect(s.groups[0].closed_unix).toBeUndefined();

      // It ended: it asks, then the group and the ended terminal are gone.
      s.rows = s.rows.map((r) => (r.id === "t-1" ? { ...r, pane_dead: true, state: null } : r));
      await page.reload();
      await named(page, LONG).getByTestId("group-menu").click({ timeout: 20_000 });
      await page.getByTestId("group-menu-close").click();
      await page.getByRole("button", { name: "Close group", exact: true }).click();
      await expect(named(page, LONG)).toHaveCount(0);
      await expect(item(page, "t-1")).toHaveCount(0);
      await expect(item(page, "t-2")).toHaveCount(1);
      expect(s.groups[0].closed_unix).toBe(AT);
    });
  });
}

test("the longest name does not widen the column beside an open terminal, whose heading says This group", async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.addInitScript(() => window.localStorage.setItem("kb-term-switch-open", "1"));
  await installFakeTerminal(page, { total: 10, seedLines: 10 });
  const s = await fakeGroups(page);
  s.groups.push({ id: "g1", name: LONG, created_unix: AT, used_unix: AT, kept: false, heading: true });
  s.rows = [row(TERM_ID), row("t-1", { cwd: "/synthetic/beta" })].map((r) => ({ ...r, group: "g1", group_name: LONG, group_by: "you", group_at_unix: AT }));
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  const column = page.getByTestId("hub-switcher");
  await expect(column.getByRole("heading", { name: "This group" })).toBeVisible({ timeout: 30_000 });
  await expect(column.getByTestId("switch-row")).toHaveCount(2);
  expect(await column.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
});
