import { test, expect, type APIRequestContext, type Page } from "./test";
import { BASE } from "./helpers";

// SNOOZE - snooze a blocked session on its own page: it leaves the header chip and stays in the list of what runs, the
// snooze survives a reload, a new blocked request wakes it, and Unsnooze brings it back. Beats go straight to the
// daemon (the hook's own wire shape, as zzz-blocked-lane does). Browser-local state only: the page must send no
// write of its own. Named `zzz-` because it adds live sessions the visual specs never expect.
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

/** A saved transcript, so that the session has its full page: before the first one the page is only its head. */
async function capture(request: APIRequestContext, sid: string, dir: string) {
  const lines = [
    { type: "user", timestamp: "2026-07-01T09:00:00Z", cwd: `/work/${dir}`, promptSource: "typed", message: { role: "user", content: "Paint the fence" } },
    { type: "assistant", timestamp: "2026-07-01T09:05:00Z", message: { role: "assistant", content: [{ type: "text", text: "The fence is painted." }] } },
  ];
  const seeded = await request.post(`${BASE}/api/kb/mem/artifacts`, {
    data: { title: `Session transcript ${sid}`, body_html: `<pre>${lines.map((l) => JSON.stringify(l)).join("\n")}</pre>`, category: "memory-session", session_id: sid },
  });
  expect(seeded.ok()).toBeTruthy();
  await expect
    .poll(
      async () => {
        const card = await request.get(`${BASE}/api/sessions/${sid}/card`);
        return card.ok() && ((await card.json()) as { capture_pending?: boolean }).capture_pending !== true;
      },
      { timeout: 20_000 },
    )
    .toBe(true);
}

/** The header chip's blocked count (0 when the chip is absent); read from the DOM text, not from layout. */
async function headerBlocked(page: Page): Promise<number> {
  const chip = page.getByTestId("header-waiting");
  if ((await chip.count()) === 0) return 0;
  const m = /(\d+) blocked/.exec((await chip.first().textContent()) ?? "");
  return m ? Number(m[1]) : 0;
}

/** The snooze choices: a menu beside the title on a computer, rows of "..." on a phone. */
async function snoozeFor(page: Page, phone: boolean, preset: "15m" | "1h"): Promise<void> {
  if (phone) {
    await page.getByTestId("session-more").click();
    const choice = page.getByTestId(`session-snooze-${preset}`);
    await expect(choice).toBeVisible();
    expect((await choice.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(43.5);
    await choice.click();
    return;
  }
  const snooze = page.getByTestId("nowf-snooze");
  await expect(snooze).toHaveAccessibleName(/^Snooze /);
  await snooze.click();
  await page.getByTestId(`nowf-snooze-${preset}`).click();
}

const UNTIL = /snoozed until (tomorrow )?\d{2}:\d{2}/;

async function expectSnoozed(page: Page, phone: boolean): Promise<void> {
  if (!phone) {
    await expect(page.getByTestId("nowf-snoozed")).toHaveText(UNTIL);
    return;
  }
  await page.getByTestId("session-more").click();
  const row = page.getByTestId("session-unsnooze");
  await expect(row).toContainText(UNTIL);
  await page.keyboard.press("Escape");
  await expect(row).toHaveCount(0);
}

async function expectAwake(page: Page, phone: boolean): Promise<void> {
  if (!phone) {
    await expect(page.getByTestId("nowf-snooze")).toBeVisible({ timeout: 25_000 });
    await expect(page.getByTestId("nowf-snoozed")).toHaveCount(0);
    return;
  }
  // The rows of the open sheet follow the session.
  await page.getByTestId("session-more").click();
  await expect(page.getByTestId("session-snooze-15m")).toBeVisible({ timeout: 25_000 });
  await expect(page.getByTestId("session-unsnooze")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("session-snooze-15m")).toHaveCount(0);
}

async function unsnooze(page: Page, phone: boolean): Promise<void> {
  if (phone) {
    await page.getByTestId("session-more").click();
    await page.getByTestId("session-unsnooze").click();
  } else await page.getByTestId("nowf-unsnooze").click();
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
      await capture(request, sid, dir);
      await beat(request, sid, dir, "start");
      await beat(request, sid, dir, "blocked", req(`first ${STAMP}`));

      const writes: string[] = [];
      page.on("request", (r) => {
        if (r.method() !== "GET" && /\/api\/(sessions|terms)/.test(r.url())) writes.push(`${r.method()} ${r.url()}`);
      });

      await page.goto(`${BASE}/sessions/${sid}`);
      await expect(page.getByTestId("session-page")).toBeVisible();
      await expectAwake(page, phone);
      const n0 = phone ? 0 : await headerBlocked(page);
      if (!phone) expect(n0).toBeGreaterThanOrEqual(1);

      await snoozeFor(page, phone, "15m");
      await expectSnoozed(page, phone);
      if (!phone) await expect.poll(() => headerBlocked(page)).toBe(n0 - 1);

      // The snooze is browser-local and survives a reload.
      await page.reload();
      await expect(page.getByTestId("session-page")).toBeVisible();
      await expectSnoozed(page, phone);
      if (!phone) await expect.poll(() => headerBlocked(page)).toBe(n0 - 1);

      // Snoozed is quiet, not gone: the session is still in the list of what runs.
      await page.goto(`${BASE}/sessions`);
      await expect(page.locator(`[data-testid="elsewhere-row"][data-session="${sid}"]`)).toBeVisible();
      await page.goto(`${BASE}/sessions/${sid}`);
      await expectSnoozed(page, phone);

      // A new blocked request (a changed fingerprint) wakes it whatever the timer says.
      await beat(request, sid, dir, "blocked", req(`second ${STAMP}`));
      await expectAwake(page, phone);
      if (!phone) await expect.poll(() => headerBlocked(page), { timeout: 25_000 }).toBe(n0);

      // Snooze again, then Unsnooze.
      await snoozeFor(page, phone, "1h");
      await expectSnoozed(page, phone);
      await unsnooze(page, phone);
      await expectAwake(page, phone);
      if (!phone) await expect.poll(() => headerBlocked(page)).toBe(n0);

      expect(writes, "snoozing must send no write of its own").toEqual([]);
    });
  });
}

suite("snooze (desktop)", false);
suite("snooze (phone 390x760)", true);
