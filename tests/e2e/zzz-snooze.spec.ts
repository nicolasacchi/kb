import { test, expect, type APIRequestContext, type Page } from "@playwright/test";
import { BASE } from "./helpers";

// SNOOZE - snooze a blocked session from the Now band: it leaves the header chip, stays listed with a "snoozed
// until" chip, the snooze survives a reload, a new blocked request wakes it, and Unsnooze brings it back. Beats
// go straight to the daemon (the hook's own wire shape, as zzz-glance-folder does). Browser-local state only:
// the page must send no write of its own. Named `zzz-` because it adds live sessions the visual specs never
// expect; assertions target our own folder, never the whole band.
const STAMP = Date.now();

async function beat(request: APIRequestContext, sid: string, dir: string, event: string, detail?: object) {
  const r = await request.post(`${BASE}/api/sessions/beat`, {
    data: {
      v: 1,
      session_id: sid,
      harness: "claude",
      event,
      at: new Date().toISOString().replace(/\.\d+Z$/, "Z"),
      cwd: `/work/${dir}`,
      ...(detail ? { detail } : {}),
    },
  });
  expect(r.status(), `beat ${event}`).toBe(200);
}

/** The header chip's blocked count (0 when the chip is absent); read from the DOM text, not from layout. */
async function headerBlocked(page: Page): Promise<number> {
  const chip = page.getByTestId("header-waiting");
  if ((await chip.count()) === 0) return 0;
  const m = /(\d+) blocked/.exec((await chip.first().textContent()) ?? "");
  return m ? Number(m[1]) : 0;
}

function suite(name: string, phone: boolean) {
  test.describe(name, () => {
    if (phone) test.use({ viewport: { width: 390, height: 760 } });
    const sid = `e2e-snooze-${phone ? "phone" : "desk"}-${STAMP}`;
    const dir = `e2e-snooze-${phone ? "phone" : "desk"}-dir-${STAMP}`;
    const req = (summary: string) => ({ reason: "needs input", request: { kind: "permission", tool: "Bash", summary } });

    test.afterAll(async ({ request }) => {
      await beat(request, sid, dir, "end");
    });

    test("snooze leaves the chip, persists, wakes on a new request, and unsnoozes", async ({ page, request }) => {
      await beat(request, sid, dir, "start");
      await beat(request, sid, dir, "blocked", req(`first ${STAMP}`));

      const writes: string[] = [];
      page.on("request", (r) => {
        if (r.method() !== "GET" && /\/api\/(sessions|terms)/.test(r.url())) writes.push(`${r.method()} ${r.url()}`);
      });

      await page.goto(`${BASE}/sessions`);
      const row = page.locator(`[data-testid="nowf-group"][data-folder="${dir}"]`).getByTestId("nowf-row");
      await expect(row).toHaveCount(1);
      await expect(row.getByTestId("nowf-snoozed")).toHaveCount(0);
      const n0 = phone ? 0 : await headerBlocked(page);
      if (!phone) expect(n0).toBeGreaterThanOrEqual(1);

      // Snooze 15 minutes from the row action.
      const snooze = row.getByTestId("nowf-snooze");
      await expect(snooze).toHaveAccessibleName(/^Snooze /);
      if (phone) {
        const box = await snooze.boundingBox();
        expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
      }
      await snooze.click();
      await page.getByTestId("nowf-snooze-15m").click();
      await expect(row.getByTestId("nowf-snoozed")).toHaveText(/^snoozed until (tomorrow )?\d{2}:\d{2}$/);
      await expect(row).toHaveCount(1);
      if (!phone) await expect.poll(() => headerBlocked(page)).toBe(n0 - 1);

      // The snooze is browser-local and survives a reload.
      await page.reload();
      await expect(row.getByTestId("nowf-snoozed")).toBeVisible();
      if (!phone) await expect.poll(() => headerBlocked(page)).toBe(n0 - 1);

      // A new blocked request (a changed fingerprint) wakes it whatever the timer says.
      await beat(request, sid, dir, "blocked", req(`second ${STAMP}`));
      await expect(row.getByTestId("nowf-snoozed")).toHaveCount(0, { timeout: 25_000 });
      if (!phone) await expect.poll(() => headerBlocked(page), { timeout: 25_000 }).toBe(n0);

      // Snooze again, then Unsnooze.
      await row.getByTestId("nowf-snooze").click();
      await page.getByTestId("nowf-snooze-1h").click();
      await expect(row.getByTestId("nowf-snoozed")).toBeVisible();
      await row.getByTestId("nowf-unsnooze").click();
      await expect(row.getByTestId("nowf-snoozed")).toHaveCount(0);
      if (!phone) await expect.poll(() => headerBlocked(page)).toBe(n0);

      expect(writes, "snoozing must send no write of its own").toEqual([]);
    });
  });
}

suite("snooze (desktop)", false);
suite("snooze (phone 390x760)", true);
