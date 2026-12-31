import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// The launcher's first view: the projects of `/api/term-starts`, each one press
// away from a new session. The answer is a route-level fake (synthetic names
// only); the terminal is the fake tap. CHROMIUM only.

const id = (t: string): string => `[data-testid="${t}"]`;
const LONG = "a-project-with-a-name-that-needs-more-than-one-line-on-a-narrow-phone";

function starts(): unknown {
  const now = Math.floor(Date.now() / 1000);
  const project = (name: string, harness = "omp") => ({
    id: `p-${name}`,
    name,
    cwd: `/synthetic/${name}`,
    harness,
    starts_30d: 3,
    last_start_unix: now - 7200,
    active_unix: now - 3600,
    last: {
      session_id: `s-${name}`,
      name: `Work on ${name}, with a title that goes on for longer than one line of a phone has room for`,
      harness,
      cwd: `/synthetic/${name}`,
      active_unix: now - 3600,
      running: false,
    },
  });
  return {
    projects: [project("garden"), project("kitchen", "claude"), project(LONG), project("porch"), project("attic"), project("shed")],
    models: { omp: "luna-6", claude: "opus-9" },
    last_harness: "omp",
  };
}

/** The projects, and the launch route; what was posted is kept. */
async function mock(page: Page): Promise<Record<string, unknown>[]> {
  const posted: Record<string, unknown>[] = [];
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  await page.route("**/api/term-starts", (route) =>
    route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(starts()) }),
  );
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    posted.push(route.request().postDataJSON() as Record<string, unknown>);
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ id: TERM_ID }) });
  });
  return posted;
}

async function open(page: Page): Promise<void> {
  await page.goto(`${BASE}/terminals`);
  await page.locator(id("hub-new")).click({ timeout: 20_000 });
  await expect(page.locator(id("launch-start-row"))).toHaveCount(5);
}

for (const vp of [
  { name: "desktop 1280x720", width: 1280, height: 720, phone: false },
  { name: "phone 390x844", width: 390, height: 844, phone: true },
]) {
  test.describe(`New session from past sessions (${vp.name})`, () => {
    test.use({ viewport: { width: vp.width, height: vp.height }, ...(vp.phone ? { hasTouch: true, isMobile: true } : {}) });

    test("opens at the projects, the first one ready; one press leads to the terminal", async ({ page }) => {
      const posted = await mock(page);
      await open(page);
      const rows = page.locator(id("launch-start-row"));
      await expect(rows.first()).toBeFocused();
      await expect(rows.first()).toHaveAccessibleName("New session in garden, omp");
      await expect(rows.first()).toContainText("usually luna-6");
      expect(posted).toEqual([]);
      if (vp.phone) {
        // A tap on rows that have only just appeared starts nothing (700 ms).
        await page.waitForTimeout(1_000);
        await rows.first().tap();
      } else {
        await page.keyboard.press("Enter");
      }
      await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`), { timeout: 15_000 });
      expect(posted).toEqual([{ harness: "omp", cwd: "/synthetic/garden" }]);
    });

    test("Esc leaves the full list first; the search finds a project; nothing is sent", async ({ page }) => {
      const posted = await mock(page);
      await open(page);
      await page.locator(id("launch-start-all")).click();
      const search = page.locator(id("launch-start-search"));
      if (vp.phone) await expect(search).not.toBeFocused();
      else await expect(search).toBeFocused();
      await expect(page.locator(id("launch-start-row"))).toHaveCount(6);
      await search.fill("SHED");
      await expect(page.locator(id("launch-start-row"))).toHaveCount(1);
      await page.locator(id("launch-start-row")).focus();
      await page.keyboard.press("Escape");
      await expect(page.locator(id("launch-start-row"))).toHaveCount(5);
      await page.keyboard.press("Escape");
      await expect(page.locator(id("launch-dialog"))).toHaveCount(0);
      expect(posted).toEqual([]);
    });

    test("a new project: a name, the check, then its folder is made and the session starts there", async ({ page }) => {
      const posted = await mock(page);
      const folders: unknown[] = [];
      await page.route("**/api/term-folders", (route) => {
        folders.push(route.request().postDataJSON());
        const body = { path: "/synthetic/my-garden", created: true, git: "made" };
        return route.fulfill({ status: 201, contentType: "application/json", body: JSON.stringify(body) });
      });
      await open(page);
      await page.locator(id("launch-start-new")).click();
      const name = page.locator(id("launch-name"));
      // No keyboard comes up by itself on a phone.
      if (vp.phone) await expect(page.locator(id("launch-form-back"))).toBeFocused();
      else await expect(name).toBeFocused();
      const line = page.locator(id("launch-name-folder"));
      const before = (await line.boundingBox())!;
      await name.fill("My garden");
      await expect(line).toHaveText("New folder: /synthetic/my-garden");
      // The first letter of the name moves nothing.
      const after = (await line.boundingBox())!;
      expect(Math.abs(after.y - before.y)).toBeLessThanOrEqual(1);
      expect(Math.abs(after.height - before.height)).toBeLessThanOrEqual(1);
      await page.locator(id("launch-name-change")).click();
      await expect(page.locator(id("launch-folder-place"))).toHaveValue("/synthetic");
      expect(await page.locator(id("launch-dialog")).evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
      if (vp.phone) {
        for (const target of await page.locator(`${id("launch-dialog")} :is(button, input:not([type=checkbox])):visible`).all()) {
          expect((await target.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
        }
      }
      await page.locator(id("launch-review")).click();
      await expect(page.locator(id("launch-confirm-cwd"))).toContainText("/synthetic/my-garden");
      expect([folders, posted]).toEqual([[], []]);
      await page.locator(id("launch-confirm")).click();
      await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`), { timeout: 15_000 });
      expect(folders).toEqual([{ parent: "/synthetic", name: "my-garden", git: true }]);
      expect(posted).toEqual([{ harness: "omp", cwd: "/synthetic/my-garden" }]);
    });

    test("from a repository: its address, the check, how far it is, then the session that started by itself", async ({ page }) => {
      const posted = await mock(page);
      const json = (body: unknown, status = 200) => ({ status, contentType: "application/json", body: JSON.stringify(body) });
      const row = {
        key: "k1", state: "making", label: "acme/garden", address: "https://github.com/acme/garden", harness: "omp",
        folder: "/synthetic/garden-2", latest: false, modules: false, step: "getting", percent: 45, bytes: 13_107_200,
        large: false, waits: true, message: false,
      };
      let done = false;
      const begun: Record<string, unknown>[] = [];
      await page.route("**/api/term-clones/mine", (route) => route.fulfill(json({ state: "ready", repos: [{ name: "acme/garden", private: true, kib: 400 }] })));
      await page.route("**/api/term-clones/look", (route) =>
        route.fulfill(json({ state: "ready", label: "acme/garden", name: "garden-2", folder: "/synthetic/garden-2", taken: "garden" })),
      );
      await page.route("**/api/term-clones", (route) => {
        if (route.request().method() !== "POST") return route.fulfill(json({ clones: [done ? { ...row, state: "made", step: undefined, waits: false, term: TERM_ID } : row] }));
        begun.push(route.request().postDataJSON() as Record<string, unknown>);
        return route.fulfill(json(row, 202));
      });
      const fits = async (): Promise<void> => {
        expect(await page.locator(id("launch-dialog")).evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
        if (!vp.phone) return;
        for (const target of await page.locator(`${id("launch-dialog")} :is(button, input:not([type=checkbox])):visible`).all()) {
          expect((await target.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
        }
      };
      await open(page);
      await page.locator(id("launch-start-new")).click();
      await page.locator(id("launch-from-repo")).click();
      await page.locator(id("launch-repo-address")).fill("gard");
      await page.locator(id("launch-repo-pick")).click();
      await expect(page.locator(id("launch-repo-folder"))).toHaveText("New folder: /synthetic/garden-2");
      await expect(page.locator(id("launch-repo-taken"))).toContainText("The name garden is taken.");
      await page.locator(id("launch-repo-change")).click();
      await fits();
      await page.locator(id("launch-review")).click();
      await expect(page.locator(id("launch-confirm-repo"))).toContainText("acme/garden");
      expect(begun).toEqual([]);
      await page.locator(id("launch-confirm")).click();
      await expect(page.locator(id("clone-line")).first()).toHaveText("Fetching it, 45%, 13 MB so far");
      await fits();
      expect(begun).toHaveLength(1);
      expect(begun[0]).toMatchObject({ address: "acme/garden", parent: "/synthetic", name: "garden-2", latest: false, modules: false });
      done = true;
      await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`), { timeout: 15_000 });
      // The host started it, not this page.
      expect(posted).toEqual([]);
    });

    test("a separate copy: ticked, it is made first, and the session starts in it", async ({ page }) => {
      const posted = await mock(page);
      const folder = "/synthetic/.worktrees/garden/login-page";
      const asked: Record<string, unknown>[] = [];
      await page.route("**/api/term-copies**", (route) => {
        const json = (status: number, body: unknown) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });
        if (route.request().method() !== "POST") {
          const name = new URL(route.request().url()).searchParams.get("name") ?? "copy-12-30";
          return json(200, { state: "ready", main: "/synthetic/garden", name, from: "main", changed: 4 });
        }
        asked.push(route.request().postDataJSON() as Record<string, unknown>);
        // The disk is slow: the first answer is that it is being made.
        if (asked.length === 1) return json(202, { state: "making", local_notes: false });
        return json(201, { state: "made", folder, cwd: folder, branch: "login-page", from: "main", local_notes: false });
      });
      await open(page);
      await page.locator(id("launch-start-change")).first().click();
      const tick = page.locator(id("launch-copy-on"));
      await expect(tick).not.toBeChecked();
      await tick.check();
      await page.locator(id("launch-copy-name")).fill("Login page");
      await expect(page.locator(id("launch-copy-line"))).toHaveText("New copy login-page, from main as it is now.");
      await expect(page.locator(id("launch-copy-note"))).toContainText("The copy stays until you ask a session to clear it.");
      expect(await page.locator(id("launch-dialog")).evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
      if (vp.phone) {
        const label = page.locator(id("launch-copy")).locator("label").first();
        expect((await label.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
      }
      expect([asked, posted]).toEqual([[], []]);
      await page.waitForTimeout(1_000);
      await page.locator(id("launch-start-go")).click();
      await expect(page.locator(id("launch-status"))).toContainText("On a slow disk this can take some minutes");
      expect(posted).toEqual([]);
      await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`), { timeout: 15_000 });
      expect(asked).toHaveLength(2);
      expect(asked[0]).toEqual({ cwd: "/synthetic/garden", name: "login-page", key: expect.any(String) });
      expect(asked[1]).toEqual(asked[0]);
      expect(posted).toEqual([{ harness: "omp", cwd: folder }]);
    });

    test("nothing is wider than the window, and on a phone every button is big enough", async ({ page }) => {
      await mock(page);
      await open(page);
      const view = page.locator(id("launch-starts"));
      const fits = async (): Promise<void> => {
        expect(await page.locator(id("launch-dialog")).evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
        expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(vp.width);
        if (!vp.phone) return;
        for (const target of await page.locator(`${id("launch-dialog")} button:visible`).all()) {
          const box = (await target.boundingBox())!;
          expect(box.height).toBeGreaterThanOrEqual(43.5);
        }
      };
      await expect(view).toBeVisible();
      await fits();
      if (vp.phone) {
        // The line under a row and its Change share one line, apart from each other.
        const go = (await page.locator(id("launch-start-goon")).first().boundingBox())!;
        const change = (await page.locator(id("launch-start-change")).first().boundingBox())!;
        expect(Math.abs(go.y - change.y)).toBeLessThanOrEqual(1);
        expect(change.x - (go.x + go.width)).toBeGreaterThanOrEqual(4);
      }
      await page.locator(id("launch-start-change")).first().click();
      await expect(page.locator(id("launch-start-go"))).toBeVisible();
      await expect(page.locator(id("launch-cwd"))).toHaveValue("/synthetic/garden");
      await fits();
    });
  });
}
