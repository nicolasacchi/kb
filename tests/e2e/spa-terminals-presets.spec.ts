import { test, expect, type BrowserContext, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// The saved launches: the list on top of the launch dialog, the menu beside New
// session, and a change on one page that shows on another. The daemon's
// /api/term-launches store is a route-level fake shared by every page of a test
// (synthetic content only); the terminal is the fake tap. CHROMIUM only.

interface Launch {
  id: string;
  name: string;
  harness: string;
  cwd: string;
  renderer?: string;
  prompt?: string;
}
interface Srv {
  rev: number;
  items: Launch[];
}

const DEMO: Launch = { id: "l_000000000001", name: "Demo", harness: "codex", cwd: "/synthetic/demo" };
const TESTS: Launch = {
  id: "l_000000000002",
  name: "Run the tests",
  harness: "claude",
  cwd: "/synthetic/a-long-folder-name-that-needs-more-than-one-line-on-a-narrow-phone/tests",
  prompt: "echo synthetic-saved-prompt",
};
const srv = (): Srv => ({ rev: 2, items: [{ ...DEMO }, { ...TESTS }] });

async function mockLaunches(page: Page, s: Srv): Promise<void> {
  await page.route(/\/api\/term-launches(\/l_[0-9a-f]+)?$/, async (route) => {
    const req = route.request();
    const reply = (status: number, body: unknown) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });
    if (req.method() === "GET") return reply(200, s);
    const body = (req.postDataJSON() ?? {}) as Record<string, string>;
    const kept = (l: Launch): Launch => ({
      id: l.id,
      name: l.name,
      harness: l.harness,
      cwd: l.cwd,
      ...(l.renderer === "fullscreen" ? { renderer: l.renderer } : {}),
      ...(l.prompt ? { prompt: l.prompt } : {}),
    });
    if (req.method() === "POST") {
      s.items.push(kept({ ...(body as unknown as Launch), id: "l_00000000000a" }));
      s.rev += 1;
      return reply(201, s);
    }
    if (req.headers()["if-match"] !== `"${s.rev}"`) {
      return reply(412, { type: "urn:kb:errors:launches-stale", title: "Precondition Failed", detail: "changed", rev: s.rev });
    }
    const at = s.items.findIndex((l) => l.id === new URL(req.url()).pathname.split("/").pop());
    if (at < 0) return reply(404, { title: "Not Found", detail: "no such saved launch" });
    if (req.method() === "DELETE") s.items.splice(at, 1);
    else s.items[at] = kept({ ...s.items[at], ...body });
    s.rev += 1;
    return reply(200, s);
  });
}

/** Answer the launch route, and keep what was posted. */
async function mockLaunch(page: Page): Promise<Record<string, unknown>[]> {
  const posted: Record<string, unknown>[] = [];
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    posted.push(route.request().postDataJSON() as Record<string, unknown>);
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ id: TERM_ID }) });
  });
  return posted;
}

/** Hold this page's SSE connect until `emit` fires one `term.launches` frame (direct transport, so page.route sees it). */
async function holdEvents(page: Page): Promise<(rev: number) => void> {
  await page.addInitScript(() => localStorage.setItem("kb:sse:transport", "direct"));
  let fire: (rev: number) => void = () => undefined;
  const first = new Promise<number>((resolve) => {
    fire = resolve;
  });
  let served = false;
  await page.route("**/api/events**", async (route) => {
    if (!served) {
      served = true;
      const rev = await first;
      return route.fulfill({
        status: 200,
        contentType: "text/event-stream",
        body: `id: 1\nevent: term.launches\ndata: ${JSON.stringify({ payload: { rev } })}\n\n`,
      });
    }
    // Later reconnects: park briefly, then answer with an empty comment frame.
    await new Promise((r) => setTimeout(r, 4000));
    return route.fulfill({ status: 200, contentType: "text/event-stream", body: ": idle\n\n" }).catch(() => undefined);
  });
  return fire;
}

const id = (t: string): string => `[data-testid="${t}"]`;

async function openDialog(page: Page): Promise<void> {
  await page.goto(`${BASE}/terminals`);
  await page.locator(id("hub-new")).click({ timeout: 20_000 });
  await expect(page.locator(id("launch-dialog"))).toBeVisible();
}

for (const vp of [
  { name: "desktop 1280x720", width: 1280, height: 720, phone: false },
  { name: "phone 360x740", width: 360, height: 740, phone: true },
]) {
  test.describe(`saved launches (${vp.name})`, () => {
    test.use({ viewport: { width: vp.width, height: vp.height } });

    test("one click launches: one POST with the form's own body, and the prompt is typed without Enter", async ({ page }) => {
      const stats = await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await mockLaunches(page, srv());
      const posted = await mockLaunch(page);
      const urls: string[] = [];
      page.on("request", (r) => urls.push(r.url()));
      await openDialog(page);
      const rows = page.locator(id("launch-saved-row"));
      await expect(rows).toHaveCount(2);
      expect(posted).toEqual([]);
      // A click on rows that have only just appeared starts nothing (700 ms).
      await page.waitForTimeout(1_000);
      await rows.nth(1).click();
      await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`), { timeout: 15_000 });
      expect(posted).toEqual([{ harness: "claude", cwd: TESTS.cwd }]);
      const typed = (): string =>
        (stats as { inputs: string[] }).inputs
          .map((f) => JSON.parse(f) as { t: string; data?: string })
          .filter((m) => m.t === "input")
          .map((m) => m.data ?? "")
          .join("");
      await expect.poll(typed, { timeout: 30_000 }).toBe(TESTS.prompt);
      if (!vp.phone) {
        // An Enter sent after the prompt would stand before this letter on the same connection.
        await page.locator(".xterm-helper-textarea").focus();
        await page.keyboard.type("x");
        await expect.poll(typed).toBe(`${TESTS.prompt}x`);
      }
      expect(urls.filter((u) => /\/api\/terms\/[^/]+\/(paste|enter|keys)$/.test(u)), "nothing is sent beside the stream").toEqual([]);
      expect(urls.filter((u) => u.includes("synthetic-saved-prompt"))).toEqual([]);
      expect(posted, "still one launch").toHaveLength(1);
    });

    test("save, edit and delete; the list stays inside the window with full-size targets", async ({ page }) => {
      const s = srv();
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await mockLaunches(page, s);
      const posted = await mockLaunch(page);
      await openDialog(page);

      // Save this launch.
      await page.locator(id("launch-harness-omp")).click();
      await page.locator(id("launch-cwd")).fill("/synthetic/new");
      await page.locator(id("launch-review")).click();
      await page.locator(id("launch-save")).click();
      await page.locator(id("launch-save-name")).fill("Mine");
      await page.locator(id("launch-save-name")).press("Enter");
      await expect(page.locator(id("launch-save-done"))).toContainText("Mine");
      await page.locator(id("launch-back")).click();
      const rows = page.locator(id("launch-saved-row"));
      await expect(rows).toHaveCount(3);
      expect(s.items[2]).toMatchObject({ name: "Mine", harness: "omp", cwd: "/synthetic/new" });

      // Edit loads it into the form.
      await page.locator(id("launch-saved-more")).nth(2).click();
      await page.locator(id("launch-saved-edit")).click();
      await expect(page.locator(id("launch-editing"))).toContainText("Mine");
      await expect(page.locator(id("launch-cwd"))).toHaveValue("/synthetic/new");
      await page.locator(id("launch-cwd")).fill("/synthetic/changed");
      await page.locator(id("launch-review")).click();
      await page.locator(id("launch-save")).click();
      await page.locator(id("launch-save-go")).click();
      await expect(page.locator(id("launch-save-done"))).toBeVisible();
      expect(s.items[2].cwd).toBe("/synthetic/changed");
      await page.locator(id("launch-back")).click();

      // Nothing is wider than the window, and on a phone every control is big enough.
      await page.locator(id("launch-saved-more")).nth(1).click();
      const saved = page.locator(id("launch-saved"));
      // The list scrolls by itself, so what is too wide in it does not widen the section.
      for (const box of [saved, saved.locator("ul")]) {
        expect(await box.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
      }
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(vp.width);
      if (vp.phone) {
        for (const button of await saved.locator("button:visible").all()) {
          const box = (await button.boundingBox())!;
          expect(box.height).toBeGreaterThanOrEqual(43.5);
          expect(box.width).toBeGreaterThanOrEqual(43.5);
        }
      }

      // Delete asks first.
      await page.locator(id("launch-saved-delete")).click();
      await page.locator(".confirm__cancel").click();
      await expect(rows).toHaveCount(3);
      await page.locator(id("launch-saved-delete")).click();
      await page.locator(".confirm__go").click();
      await expect(rows).toHaveCount(2);
      await expect(rows.nth(1)).toContainText("Mine");
      expect(posted).toEqual([]);
    });
  });
}

test.describe("saved launches on the Terminals page and on a second page", () => {
  test("the menu beside New session walks with the arrows and launches with Enter", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await mockLaunches(page, srv());
    const posted = await mockLaunch(page);
    await page.goto(`${BASE}/terminals`);
    await page.locator(id("hub-saved")).click({ timeout: 20_000 });
    const items = page.getByRole("menuitem");
    await expect(items).toHaveText([`Demo (Codex), ${DEMO.cwd}`, `Run the tests (Claude Code), ${TESTS.cwd}`]);
    await expect(items.first()).toBeFocused();
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("ArrowUp");
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`), { timeout: 15_000 });
    expect(posted).toEqual([{ harness: "codex", cwd: DEMO.cwd }]);
  });

  test("what one page saves shows on another through the event; a stale rename there says so", async ({ browser }) => {
    const s: Srv = { rev: 0, items: [] };
    const ctx: BrowserContext = await browser.newContext({ viewport: { width: 1280, height: 720 } });
    try {
      const a = await ctx.newPage();
      const b = await ctx.newPage();
      for (const p of [a, b]) {
        await installFakeTerminal(p, { total: 300, seedLines: 100 });
        await mockLaunches(p, s);
      }
      const emit = await holdEvents(b);
      const read = b.waitForResponse((r) => r.url().endsWith("/api/term-launches"));
      await b.goto(`${BASE}/terminals`);
      await read;
      await expect(b.locator(id("hub-new"))).toBeVisible();
      await expect(b.locator(id("hub-saved"))).toHaveCount(0);

      await openDialog(a);
      await a.locator(id("launch-cwd")).fill("/synthetic/new");
      await a.locator(id("launch-review")).click();
      await a.locator(id("launch-save")).click();
      await a.locator(id("launch-save-go")).click();
      await expect(a.locator(id("launch-save-done"))).toBeVisible();
      emit(s.rev);
      await expect(b.locator(id("hub-saved"))).toBeVisible({ timeout: 20_000 });

      // The list moves on without telling B; its rename is refused, says so, and shows the new list.
      await b.locator(id("hub-new")).click();
      await expect(b.locator(id("launch-saved-row"))).toHaveCount(1);
      s.items[0].name = "Theirs";
      s.rev += 1;
      await b.locator(id("launch-saved-more")).click();
      await b.locator(id("launch-saved-rename")).click();
      await b.locator(id("launch-saved-name")).fill("Mine");
      await b.locator(id("launch-saved-name")).press("Enter");
      await expect(b.locator(id("launch-saved-error"))).toContainText("changed on another device");
      await expect(b.locator(id("launch-saved-row"))).toContainText("Theirs");
    } finally {
      await ctx.close();
    }
  });
});
