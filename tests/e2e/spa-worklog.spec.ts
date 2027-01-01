import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { admitted, stubWorklog } from "./fixtures/worklog";

// The Worklog, `/sessions`: the last 7 days by project, over a week of made-up work (fixtures/worklog.ts), so what is
// held here is the page: how little stands above the first conversation, that nothing jumps, its addresses, its keys
// and its targets. What the daemon answers is pinned in crates/kb-server; that a real capture gets a row is in
// spa-session-page.spec.ts; what runs now is in zzz-blocked-lane.spec.ts.

const id = (t: string) => `[data-testid="${t}"]`;
const item = (page: Page, sid: string) => page.locator(`${id("worklog-item")}[data-session-id="${sid}"]`);

async function open(page: Page, path = "/sessions"): Promise<void> {
  await page.goto(`${BASE}${path}`);
  await expect(page.locator(id("worklog-row")).first()).toBeVisible({ timeout: 20_000 });
}

test.describe("Worklog on a computer", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("the first conversation is above 260 px, with five controls before the list and no filled button", async ({ page }) => {
    await admitted(page);
    await stubWorklog(page);
    await open(page);
    await page.evaluate(() => document.fonts.ready);
    const m = await page.evaluate(() => {
      const view = document.querySelector<HTMLElement>('[data-testid="worklog-view"]')!;
      const list = view.querySelector<HTMLElement>(".kb-wlog__groups")!;
      const probe = document.body.appendChild(document.createElement("i"));
      probe.style.background = "var(--accent)";
      const accent = getComputedStyle(probe).backgroundColor;
      probe.remove();
      const before = [...view.querySelectorAll<HTMLElement>('a[href], button, input, select, textarea, summary, [tabindex="0"]')].filter(
        (e) => !list.contains(e) && (e.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0 && e.getClientRects().length > 0,
      );
      // The switch, the two arrows, the search field and the row of projects are one control each.
      const unit = (e: HTMLElement): string => {
        const name = e.dataset.testid ?? "";
        if (e.closest('[data-testid="worklog-switch"]')) return "switch";
        if (name === "worklog-earlier" || name === "worklog-later") return "arrows";
        if (e.closest("form")) return "search";
        if (e.closest('[data-testid="worklog-chips"]')) return "projects";
        return name || e.outerHTML.slice(0, 80);
      };
      return {
        y: view.querySelector('[data-testid="worklog-row"]')!.getBoundingClientRect().top,
        units: [...new Set(before.map(unit))].sort(),
        filled: before.filter((e) => getComputedStyle(e).backgroundColor === accent).map((e) => e.outerHTML.slice(0, 80)),
      };
    });
    expect(m.units).toEqual(["arrows", "projects", "search", "switch", "worklog-menu"]);
    expect(m.filled).toEqual([]);
    expect(m.y).toBeLessThan(260);
  });

  test("nothing jumps when the days arrive", async ({ page }) => {
    await admitted(page);
    await page.addInitScript(() => {
      const w = window as unknown as { __shift: number };
      w.__shift = 0;
      new PerformanceObserver((list) => {
        for (const e of list.getEntries() as unknown as { value: number; hadRecentInput: boolean }[]) if (!e.hadRecentInput) w.__shift += e.value;
      }).observe({ type: "layout-shift", buffered: true });
    });
    await stubWorklog(page, 600);
    await open(page);
    await page.waitForTimeout(500);
    expect(await page.evaluate(() => (window as unknown as { __shift: number }).__shift)).toBeLessThan(0.05);
  });

  test("it opens on 7 days by project; one day, a project and the days before each have an address", async ({ page }) => {
    await admitted(page);
    const asked = await stubWorklog(page);
    await open(page);
    await expect(page.locator(id("worklog-view"))).toHaveAttribute("data-days", "7");
    await expect(page.locator(id("worklog-when"))).toHaveText("What was done, May 8 to May 14");
    await expect(page.locator(id("worklog-view")).getByRole("heading", { level: 1 })).toHaveText("Worklog");
    await expect(page.locator(id("worklog-view")).getByRole("heading", { level: 2 })).toHaveText(["garden", "recipes", "atlas"]);
    await expect(item(page, "wl-garden-1")).toContainText("The valve opens at six");
    await expect(item(page, "wl-garden-1")).not.toContainText("**");
    // The short runs are named and closed.
    await expect(item(page, "wl-short-1")).toHaveCount(0);
    const short = page.locator(id("worklog-short"));
    await expect(short.locator("summary")).toHaveText("and 2 short runs");
    await short.locator("summary").click();
    await expect(item(page, "wl-short-1")).toBeVisible();

    await page.locator(id("worklog-chip"), { hasText: "recipes" }).click();
    await expect(page).toHaveURL(/\/sessions\?project=-work-recipes$/);
    await expect(page.locator(id("worklog-view")).getByRole("heading", { level: 2 })).toHaveText(["recipes"]);
    await page.locator(id("worklog-chip"), { hasText: "All projects" }).click();
    await expect(page).toHaveURL(/\/sessions$/);

    await page.locator(id("worklog-days-1")).click();
    await expect(page).toHaveURL(/\/sessions\?days=1$/);
    await expect(page.locator(id("worklog-when"))).toHaveText("What was done today");
    await expect(page.locator(`${id("worklog-commits")} > summary`)).toHaveText("2 commits");
    await page.locator(id("worklog-earlier")).click();
    await expect(page).toHaveURL(/\/sessions\?days=1&d=2026-05-13$/);
    await expect(page.locator(id("worklog-when"))).toHaveText("What was done on Wednesday, May 13");
    // A project is chosen from the answer that is there, not asked for.
    expect(asked.every((a) => a.includes("detail=day") && a.includes("fold=short") && !a.includes("project="))).toBe(true);
  });

  test("the addresses of the pages that were here before lead where their content is", async ({ page }) => {
    await admitted(page);
    await stubWorklog(page);
    for (const [old, now] of [
      ["/day?d=2026-05-12", /\/sessions\?d=2026-05-12&days=1$/],
      ["/sessions?folder=/work/recipes", /\/sessions\?project=recipes$/],
      ["/sessions?focus=wl-garden-1", /\/sessions\/wl-garden-1$/],
      ["/sessions?view=threads", /\/sessions\?view=threads$/],
    ] as const) {
      await page.goto(`${BASE}${old}`);
      await expect(page, old).toHaveURL(now);
    }
    // A view that is gone is the Worklog itself.
    await expect(page.locator(id("worklog-view"))).toHaveAttribute("data-days", "7");
  });

  test("the keyboard: [ and ] for the days, j and k and the arrows for the rows, and Back from a session", async ({ page }) => {
    await admitted(page);
    await stubWorklog(page);
    await open(page);
    await page.keyboard.press("j");
    await expect(item(page, "wl-garden-1").locator(id("worklog-row"))).toBeFocused();
    await page.keyboard.press("j");
    await expect(item(page, "wl-garden-2").locator(id("worklog-row"))).toBeFocused();
    await page.keyboard.press("k");
    await page.keyboard.press("ArrowDown");
    await expect(item(page, "wl-garden-2").locator(id("worklog-row"))).toBeFocused();
    await page.keyboard.press("End");
    await expect(item(page, "wl-atlas-1").locator(id("worklog-row"))).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/\/sessions\/wl-atlas-1$/);
    await page.goBack();
    await expect(page.locator(id("worklog-row")).first()).toBeVisible();

    await page.keyboard.press("[");
    await expect(page).toHaveURL(/\/sessions\?d=2026-05-07$/);
    // The address is there before the page is: the next key counts from what is drawn.
    await expect(page.locator(id("worklog-when"))).toHaveText("What was done, May 1 to May 7");
    await page.keyboard.press("]");
    await expect(page).toHaveURL(/\/sessions$/);
    // In the field they are letters.
    await page.locator(id("worklog-search-input")).fill("");
    await page.locator(id("worklog-search-input")).press("[");
    await expect(page).toHaveURL(/\/sessions$/);
  });

  test("every control has a name, every group is a named region, and the arrow that leads nowhere says so", async ({ page }) => {
    await admitted(page);
    await stubWorklog(page);
    await open(page);
    const nameless = await page.locator(id("worklog-view")).evaluate((view) =>
      [...view.querySelectorAll<HTMLElement>("a[href], button, input, summary")]
        .filter((e) => ((e.getAttribute("aria-label") ?? "") || (e.textContent ?? "")).trim() === "")
        .map((e) => e.outerHTML.slice(0, 100)),
    );
    expect(nameless).toEqual([]);
    for (const name of ["garden", "recipes", "atlas"]) await expect(page.getByRole("region", { name, exact: true })).toBeVisible();
    await expect(page.getByRole("navigation", { name: "Projects" })).toBeVisible();
    await expect(page.getByRole("search", { name: "Search past conversations" })).toBeVisible();
    await expect(page.locator(id("worklog-days-7"))).toHaveAttribute("aria-current", "true");
    await expect(page.locator(id("worklog-later"))).toHaveAttribute("aria-disabled", "true");
    // One stop for Tab in the rows, not one for each.
    await expect(page.locator(`${id("worklog-row")}[tabindex="0"]`)).toHaveCount(1);
  });
});

test.describe("Worklog on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("44 px targets, nothing sideways, and the search field behind its icon", async ({ page }) => {
    await admitted(page);
    await stubWorklog(page);
    await open(page);
    const m = await page.evaluate(() => {
      const small = [...document.querySelectorAll<HTMLElement>('[data-testid="worklog-view"] :is(a[href], button, input, summary)')]
        .map((e) => ({ what: (e.dataset.testid ?? e.textContent ?? "").slice(0, 40), r: e.getBoundingClientRect() }))
        .filter((e) => e.r.width > 0 && (e.r.width < 43.5 || e.r.height < 43.5))
        .map((e) => `${e.what} ${e.r.width}x${e.r.height}`);
      return { small, sideways: document.documentElement.scrollWidth - window.innerWidth };
    });
    expect(m.small).toEqual([]);
    expect(m.sideways).toBeLessThanOrEqual(0);

    // Nothing runs: no empty row between the controls and the projects.
    const controls = (await page.locator(id("worklog-menu")).boundingBox())!;
    const chips = (await page.locator(id("worklog-chips")).boundingBox())!;
    expect(chips.y - controls.y - controls.height).toBeLessThanOrEqual(24);

    await expect(page.locator(id("worklog-search-input"))).toHaveCount(0);
    await page.locator(id("worklog-search-toggle")).click();
    await expect(page.locator(id("worklog-search-input"))).toBeFocused();
  });
});

// A named group of terminals, found again. The daemon of the suite has no group, so both reads are faked here.
for (const vp of [
  { name: "computer", width: 1280, height: 720 },
  { name: "phone", width: 390, height: 844 },
]) {
  test.describe(`a named group in the Worklog (${vp.name})`, () => {
    test.use({ viewport: { width: vp.width, height: vp.height } });

    test("is chosen from one control, lists its sessions and opens again when closed", async ({ page }) => {
      await admitted(page);
      await stubWorklog(page);
      const group = { id: "g_0123456789ab", name: "Reader fonts", created_unix: 1, used_unix: 1, kept: true, heading: true, closed_unix: 2 as number | undefined };
      await page.route(/\/api\/groups(\/[^?]*)?(\?.*)?$/, (route) => {
        if (route.request().method() === "PATCH") delete group.closed_unix;
        return route.fulfill({ json: { rev: 1, groups: [group] } });
      });
      const asked: string[] = [];
      await page.route(/\/api\/sessions\?/, (route) => {
        asked.push(new URL(route.request().url()).search);
        const saved = { kb: "sessions", session_id: "saved-1", display_name: "work of the group", harness: "omp", started_at: 1_699_990_000, ended_at: 1_700_000_000 };
        return route.fulfill({ json: { sessions: [saved] } });
      });
      await open(page);
      await page.locator(id("worklog-group-pick")).click();
      const choice = page.locator(id("worklog-group-choice"), { hasText: "Reader fonts" });
      await expect(choice).toBeInViewport({ ratio: 1 });
      await choice.click();
      await expect(page).toHaveURL(/\/sessions\?group=g_0123456789ab$/);
      await expect(item(page, "saved-1")).toBeVisible();
      expect(asked).toContain("?limit=20&group=g_0123456789ab");
      await page.locator(id("worklog-group-open")).click();
      await expect(page.locator(id("worklog-group-open"))).toHaveCount(0);
      expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
    });
  });
}
