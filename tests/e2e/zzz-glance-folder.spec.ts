import { test, expect, type APIRequestContext, type Page } from "@playwright/test";
import { BASE } from "./helpers";

// GLANCE3 - the /sessions Now band's By folder view. Beats go straight to the daemon (the hook's own wire
// shape, as zzz-blocked-lane does): one session blocked in one folder, one working in another. The page must
// group them by folder with the blocked folder first, show the summary line, offer only read-only links,
// switch to the old lanes and back, keep the choice across a reload and send nothing of its own.
//
// Named `zzz-` for the same reason as zzz-blocked-lane: it adds live sessions the visual specs never expect,
// so assertions target our own two folders, never the whole band.
const STAMP = Date.now();
const BLOCKED_SID = `e2e-glance-blocked-${STAMP}`;
const WORKING_SID = `e2e-glance-working-${STAMP}`;
const BLOCKED_DIR = `e2e-glance-alpha-${STAMP}`;
const WORKING_DIR = `e2e-glance-beta-${STAMP}`;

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

function folderOrder(page: Page) {
  return page.getByTestId("nowf-group").evaluateAll((els) => els.map((e) => e.getAttribute("data-folder") ?? ""));
}

test.describe("By folder", () => {
  test.afterAll(async ({ request }) => {
    await beat(request, BLOCKED_SID, BLOCKED_DIR, "end");
    await beat(request, WORKING_SID, WORKING_DIR, "end");
  });

  test("groups by folder, blocked first, read-only, toggles and remembers", async ({ page, request }) => {
    await beat(request, BLOCKED_SID, BLOCKED_DIR, "start");
    await beat(request, WORKING_SID, WORKING_DIR, "start");
    await beat(request, BLOCKED_SID, BLOCKED_DIR, "blocked", {
      reason: "Claude needs your permission to use Bash",
      tool: "Bash",
    });

    // Nothing the page does may write to the sessions or terminal tiers: collect every non-GET it sends.
    const writes: string[] = [];
    page.on("request", (req) => {
      if (req.method() !== "GET" && /\/api\/(sessions|terms)/.test(req.url())) writes.push(`${req.method()} ${req.url()}`);
    });

    await page.goto(`${BASE}/sessions`);
    const band = page.getByTestId("sessions-now-band");
    await expect(band).toBeVisible();
    await expect(band).toHaveAttribute("data-now-view", "folder");

    // The blocked folder precedes the working one.
    await expect(page.locator(`[data-testid="nowf-group"][data-folder="${WORKING_DIR}"]`)).toBeVisible();
    const order = await folderOrder(page);
    expect(order.indexOf(BLOCKED_DIR)).toBeGreaterThanOrEqual(0);
    expect(order.indexOf(BLOCKED_DIR)).toBeLessThan(order.indexOf(WORKING_DIR));

    // The blocked row reads in the beat's own words, with the kind badge and no invented text.
    const group = page.locator(`[data-testid="nowf-group"][data-folder="${BLOCKED_DIR}"]`);
    const row = group.getByTestId("nowf-row");
    await expect(row).toHaveCount(1);
    await expect(row.getByTestId("nowf-kind")).toHaveText("permission");
    await expect(row.getByTestId("nowf-request-text")).toHaveText("Claude needs your permission to use Bash");
    await expect(row.getByTestId("nowf-state")).toContainText("needs you");

    // Links only: Open session always (the terminal link only on an admitted, bound row).
    await expect(row.getByTestId("nowf-open-session")).toHaveAttribute("href", `/sessions/${BLOCKED_SID}`);
    await expect(row.getByRole("link")).toHaveCount(await row.getByTestId("nowf-open-terminal").count() + 1);

    // The summary line and the Header chip anchor.
    await expect(page.getByTestId("now-summary")).toContainText(/needs? you/);
    await expect(page.getByTestId("now-summary-needyou")).toHaveText(/^(1 needs|(?!1 )\d+ need) you$/);
    expect(await page.locator("#kb-now-blocked").count()).toBe(1);
    await expect(page.getByTestId("header-waiting")).toHaveAttribute("href", /#kb-now-blocked$/);

    // By state restores today's lanes, and the choice survives a reload.
    await page.getByRole("button", { name: "By state" }).click();
    await expect(page.getByTestId("now-lane-blocked")).toBeVisible();
    await expect(page.getByTestId("nowf-group")).toHaveCount(0);
    await page.reload();
    await expect(page.getByTestId("now-lane-blocked")).toBeVisible();
    await page.getByRole("button", { name: "By folder" }).click();
    await expect(group).toBeVisible();

    expect(writes, "the page must send no write of its own").toEqual([]);
  });

  // GLANCE1's wire: a blocked beat's `detail.request` rides the real route, and the page shows it in the daemon's
  // words: the kind badge, the text, the options as plain text. Nothing here is a control that writes.
  test("shows the real request for each kind, options as text, and follows a changed request", async ({ page, request }) => {
    const kinds = [
      { kind: "permission", sid: `e2e-glance-req-perm-${STAMP}`, dir: `e2e-glance-perm-${STAMP}`, req: { kind: "permission", tool: "Bash", summary: `npm run build ${STAMP}` }, text: `npm run build ${STAMP}` },
      { kind: "question", sid: `e2e-glance-req-q-${STAMP}`, dir: `e2e-glance-q-${STAMP}`, req: { kind: "question", question: `Which database ${STAMP}?`, options: ["Postgres", "SQLite", "MySQL"] }, text: `Which database ${STAMP}?` },
      { kind: "plan", sid: `e2e-glance-req-plan-${STAMP}`, dir: `e2e-glance-plan-${STAMP}`, req: { kind: "plan", summary: `Refactor the parser ${STAMP}` }, text: `Refactor the parser ${STAMP}` },
    ];
    try {
      for (const k of kinds) {
        await beat(request, k.sid, k.dir, "start");
        await beat(request, k.sid, k.dir, "blocked", { reason: "needs input", request: k.req });
      }
      const writes: string[] = [];
      page.on("request", (req) => {
        if (req.method() !== "GET" && /\/api\/(sessions|terms)/.test(req.url())) writes.push(`${req.method()} ${req.url()}`);
      });
      await page.goto(`${BASE}/sessions`);
      for (const k of kinds) {
        const row = page.locator(`[data-testid="nowf-group"][data-folder="${k.dir}"]`).getByTestId("nowf-row");
        await expect(row).toHaveCount(1);
        await expect(row.getByTestId("nowf-kind")).toHaveText(k.kind);
        await expect(row.getByTestId("nowf-request-text")).toHaveText(k.text);
        if (k.kind === "permission") await expect(row.getByTestId("nowf-request-tool")).toContainText("Bash");
      }
      // Options are text only: three list items, no button or link inside the list.
      const qrow = page.locator(`[data-testid="nowf-group"][data-folder="${kinds[1].dir}"]`).getByTestId("nowf-row");
      await expect(qrow.getByTestId("nowf-option")).toHaveText(["Postgres", "SQLite", "MySQL"]);
      await expect(qrow.getByTestId("nowf-options").locator("button, a, input, [role=button]")).toHaveCount(0);

      // A changed request on the same blocked session refreshes the row (session.state, or the poll as backstop).
      await beat(request, kinds[1].sid, kinds[1].dir, "blocked", {
        reason: "needs input",
        request: { kind: "question", question: `Which cache ${STAMP}?`, options: ["Redis"] },
      });
      await expect(qrow.getByTestId("nowf-request-text")).toHaveText(`Which cache ${STAMP}?`, { timeout: 20_000 });
      await expect(qrow.getByTestId("nowf-option")).toHaveText(["Redis"]);

      expect(writes, "the page must send no write of its own").toEqual([]);
    } finally {
      for (const k of kinds) await beat(request, k.sid, k.dir, "end");
    }
  });
});
