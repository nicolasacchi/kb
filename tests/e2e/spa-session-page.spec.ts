import { test, expect } from "./test";
import { PORT } from "./helpers";
import { SETTLE, boxesOf } from "./fixtures/boxes";

// A4 — the per-session page at /sessions/:sid.
//
// Seeding uses the same mechanism as spa-sessions.spec.ts: POST a
// memory-session artifact with a JSONL `<pre>` body so the indexer's
// session-enrichment hook fires. Lineage (root/parent) rides in an
// `adapter-meta` JSONL record (`parentSessionId`/`rootSessionId`), which
// the enrichment parser folds into the V0047 columns. All content is
// synthetic. Session ids use unique prefixes (the e2e harness shares one
// daemon across specs).

async function seedSession(
  page: import("@playwright/test").Page,
  base: string,
  sid: string,
  opts: {
    prompt: string;
    closing: string;
    /** What the person asked after that. A session of one request is a short run on the Worklog. */
    then?: string;
    harness?: string;
    parent?: string;
    root?: string;
  },
): Promise<void> {
  const lines: string[] = [];
  if (opts.harness !== undefined || opts.parent !== undefined || opts.root !== undefined) {
    lines.push(
      JSON.stringify({
        type: "adapter-meta",
        harness: opts.harness ?? "claude",
        sessionId: sid,
        ...(opts.parent !== undefined
          ? { parentSessionId: opts.parent }
          : {}),
        ...(opts.root !== undefined ? { rootSessionId: opts.root } : {}),
      }),
    );
  }
  lines.push(
    `{"type":"user","timestamp":"2026-07-01T09:00:00Z","cwd":"/proj/a4","gitBranch":"main","promptSource":"typed","message":{"role":"user","content":${JSON.stringify(opts.prompt)}}}`,
  );
  lines.push(
    `{"type":"assistant","timestamp":"2026-07-01T09:05:00Z","message":{"role":"assistant","content":[{"type":"text","text":${JSON.stringify(opts.closing)}}]}}`,
  );
  if (opts.then !== undefined) {
    lines.push(
      `{"type":"user","timestamp":"2026-07-01T09:06:00Z","cwd":"/proj/a4","gitBranch":"main","promptSource":"typed","message":{"role":"user","content":${JSON.stringify(opts.then)}}}`,
    );
  }
  const seed = await page.request.post(`${base}/api/kb/mem/artifacts`, {
    data: {
      title: `Session transcript 20260701T0900${sid.slice(-4)}Z`,
      body_html: `<pre>${lines.join("\n")}</pre>`,
      category: "memory-session",
      session_id: sid,
    },
  });
  expect(seed.ok()).toBeTruthy();
}

async function waitForList(
  page: import("@playwright/test").Page,
  base: string,
  pred: (sessions: { session_id: string; child_count?: number }[]) => boolean,
  what: string,
): Promise<void> {
  const deadline = Date.now() + 20_000;
  let last: unknown = null;
  while (Date.now() < deadline) {
    const r = await page.request.get(`${base}/api/sessions`);
    if (r.ok()) {
      const b = (await r.json()) as {
        sessions: { session_id: string; child_count?: number }[];
      };
      last = b.sessions;
      if (pred(b.sessions)) return;
    }
    await new Promise((rs) => setTimeout(rs, 200));
  }
  throw new Error(
    `list never reached: ${what} (last: ${JSON.stringify(last)?.slice(0, 400)})`,
  );
}

test.describe("A4 — session page", () => {
  test("session page at 1280: sections open, one column; its Worklog row opens it; back link returns", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1280, height: 844 });
    const base = `http://127.0.0.1:${PORT}`;
    const sid = "spec-a4-page-0001";
    await seedSession(page, base, sid, {
      prompt: "page walkthrough",
      then: "and once more",
      closing: "Done.",
    });
    await waitForList(
      page,
      base,
      (sessions) => sessions.some((s) => s.session_id === sid),
      "session must surface in /api/sessions",
    );

    // Arrive the way the operator does: from its row on the Worklog. A posted capture counts as begun today.
    const list = "/sessions?days=1&project=a4";
    await page.goto(`${base}${list}`);
    await page.locator(`[data-testid="worklog-item"][data-session-id="${sid}"] [data-testid="worklog-row"]`).click();
    await expect(page).toHaveURL(new RegExp(`/sessions/${sid}$`));
    await expect(page.locator('[data-testid="session-page"]')).toBeVisible();

    // Sections are open at 1280px and stacked in one column.
    const outcome = page.locator('[data-testid="session-sec-outcome"]');
    await expect(outcome).toHaveAttribute("open", "");
    const transcript = page.locator('[data-testid="session-sec-transcript"]');
    await expect(transcript).toBeVisible();
    await expect(async () => {
      const box = await boxesOf(page, { outcome: '[data-testid="session-sec-outcome"]', transcript: '[data-testid="session-sec-transcript"]' });
      expect(box.transcript.y).toBeGreaterThan(box.outcome.y);
    }).toPass(SETTLE);

    // The back link returns to the page the row was on.
    await page.locator('[data-testid="session-back"]').click();
    await expect(page).toHaveURL(`${base}${list}`);
  });

  // DK-SESS-A: from 1200px the page is two columns (the sections, and a sticky side card with the request the
  // session started from); below it one column of sections, without the card.
  test("session page: two columns at 1280, one column at 1100", async ({ page }) => {
    const base = `http://127.0.0.1:${PORT}`;
    const sid = "spec-dksessa-cols-0001";
    await seedSession(page, base, sid, { prompt: "columns walkthrough", closing: "Done." });
    await waitForList(page, base, (sessions) => sessions.some((s) => s.session_id === sid), "session must surface");

    await page.setViewportSize({ width: 1280, height: 720 });
    await page.goto(`${base}/sessions/${sid}`);
    await expect(page.locator('[data-testid="session-page"]')).toBeVisible();
    const side = page.locator('[data-testid="session-side-card"]');
    const parts = { side: '[data-testid="session-side-card"]', outcome: '[data-testid="session-sec-outcome"]' };
    // The request is the title here, so the card is empty; its column is there all the same.
    await expect(side).toBeAttached();
    await expect(async () => {
      const wide = await boxesOf(page, parts);
      expect(wide.side.x).toBeGreaterThan(wide.outcome.x + wide.outcome.width - 1);
      expect(wide.side.y).toBeLessThanOrEqual(wide.outcome.y + 1);
    }).toPass(SETTLE);

    await page.setViewportSize({ width: 1100, height: 720 });
    await expect(side).toBeHidden();
    // One column: the sections start at the title's left edge.
    await expect(async () => {
      const narrow = await boxesOf(page, { head: ".kb-sp__head", outcome: parts.outcome });
      expect(Math.abs(narrow.head.x - narrow.outcome.x)).toBeLessThan(2);
    }).toPass(SETTLE);
  });

  // WAYS: one filled button, seen without a scroll, one press from the launcher.
  for (const size of [{ width: 1280, height: 720 }, { width: 390, height: 844 }]) {
    test(`session page at ${size.width}x${size.height}: Go on is the one filled button and opens the launcher`, async ({ page }) => {
      await page.setViewportSize(size);
      const base = `http://127.0.0.1:${PORT}`;
      const sid = `spec-ways-go-${size.width}-0001`;
      await page.route("**/api/identity*", async (route) => {
        const response = await route.fetch();
        await route.fulfill({ response, json: { ...(await response.json()), terminal_admitted: true } });
      });
      await page.route("**/api/terms", (route) => route.fulfill({ json: { terms: [] } }));
      await seedSession(page, base, sid, { prompt: "ways walkthrough", closing: "Done." });
      await waitForList(page, base, (sessions) => sessions.some((s) => s.session_id === sid), "session must surface");
      await page.goto(`${base}/sessions/${sid}`);

      const go = page.locator('[data-testid="continue-in-terminal"]');
      await expect(go).toBeInViewport({ timeout: 20_000 });
      await expect(go).toHaveText("Go on");
      await expect(page.locator(".kb-sp__go")).toHaveCount(1);
      const fill = await go.evaluate((el) => getComputedStyle(el).backgroundColor);
      expect(fill).not.toBe("rgba(0, 0, 0, 0)");
      // The id and the command are behind "...", not on the page.
      const shown = page.locator('[data-testid="session-page"]');
      await expect(shown).not.toContainText(sid);
      await page.locator('[data-testid="session-more"]').click();
      await expect(page.locator('[data-testid="session-copy-id"]')).toBeVisible();
      await expect(page.locator('[data-testid="session-copy-resume"]')).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(page.locator('[data-testid="session-copy-id"]')).toHaveCount(0);

      if (size.width < 860) {
        // Directly below the title bar, as wide as it, and a full touch target.
        await expect(async () => {
          const box = await boxesOf(page, { bar: '[data-testid="session-titlebar"]', go: '[data-testid="continue-in-terminal"]' });
          expect(box.go.width).toBeGreaterThan(size.width * 0.85);
          expect(box.go.height).toBeGreaterThanOrEqual(43.5);
          expect(box.go.y).toBeGreaterThanOrEqual(box.bar.y + box.bar.height - 1);
          expect(box.go.y - (box.bar.y + box.bar.height)).toBeLessThan(24);
        }).toPass(SETTLE);
      }
      await go.click();
      await expect(page.locator('[data-testid="launch-dialog"]')).toBeVisible({ timeout: 15_000 });
    });
  }

  // "Move here": one button in the place of "Go on", and nothing below it moves when it comes.
  for (const [harness, size] of [
    ["claude", { width: 1280, height: 720 }],
    ["omp", { width: 390, height: 844 }],
  ] as const) {
    test(`a ${harness} session outside kb moves here at ${size.width}x${size.height}`, async ({ page }) => {
      await page.setViewportSize(size);
      const base = `http://127.0.0.1:${PORT}`;
      const sid = `spec-move-${harness}-0001`;
      const live = {
        session_id: sid, harness, holder: "human", state: "waiting", source: "hook", confidence: "observed",
        since_unix: 1_700_000_000, since_secs: 60, resume: "", blocked: false, place: "outside",
      };
      let stands: Record<string, unknown> = { state: "busy" };
      const sent: unknown[] = [];
      await page.route("**/api/identity*", async (route) => {
        const response = await route.fetch();
        await route.fulfill({ response, json: { ...(await response.json()), terminal_admitted: true } });
      });
      await page.route("**/api/terms", (route) => route.fulfill({ json: { terms: [], move_in: true } }));
      await page.route("**/api/sessions/live-status", (route) => route.fulfill({ json: { sessions: [live] } }));
      await page.route(`**/api/terms/move/${sid}`, (route) => {
        if (route.request().method() !== "POST") return route.fulfill({ json: stands });
        sent.push(route.request().postDataJSON());
        stands = { state: "no", last: { no: 5, end: "moved", term: "abcd1234" } };
        return route.fulfill({ status: 202, json: { state: "moving", no: 5 } });
      });
      await seedSession(page, base, sid, { prompt: "move walkthrough", closing: "Done.", harness });
      await waitForList(page, base, (sessions) => sessions.some((s) => s.session_id === sid), "session must surface");
      await page.goto(`${base}/sessions/${sid}`);

      await expect(page.locator('[data-testid="move-busy"]')).toHaveText("Busy there. You can move it when it is done.", { timeout: 20_000 });
      await expect(page.locator(".kb-sp__go")).toHaveCount(0);
      const below = async () => (await boxesOf(page, { facts: '[data-testid="session-facts"]' })).facts.y;
      await page.evaluate(() => document.fonts.ready);
      const before = await below();
      stands = { state: "ready", seen: "m1" };
      const move = page.locator('[data-testid="move-here"]');
      await expect(move).toBeInViewport({ timeout: 20_000 });
      expect(Math.abs((await below()) - before)).toBeLessThan(1.5);
      if (size.width < 860) {
        const box = await boxesOf(page, { move: '[data-testid="move-here"]' });
        expect(box.move.width).toBeGreaterThan(size.width * 0.85);
        expect(box.move.height).toBeGreaterThanOrEqual(43.5);
      }

      await move.click();
      const go = page.locator(".confirm__go");
      await expect(go).toBeVisible();
      await expect(page.getByText("It stops in the other window and goes on here.")).toBeVisible();
      await expect(page.getByText("Text you typed there and did not send will be lost.")).toHaveCount(harness === "claude" ? 1 : 0);
      expect(sent).toEqual([]);
      await go.click();
      await expect(page).toHaveURL(/\/terminals\/abcd1234/, { timeout: 15_000 });
      await expect(page.getByText("Moved. You can close the other window.")).toBeVisible();
      expect(sent).toHaveLength(1);
      expect(sent[0]).toMatchObject({ seen: "m1" });
    });
  }

  test("session page at 390: Outcome open, other sections collapsed, no horizontal overflow", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const base = `http://127.0.0.1:${PORT}`;
    const sid = "spec-a4-page-0002";
    await seedSession(page, base, sid, {
      prompt: "phone walkthrough",
      closing: "Done.",
    });
    await waitForList(
      page,
      base,
      (sessions) => sessions.some((s) => s.session_id === sid),
      "session must surface in /api/sessions",
    );
    await page.goto(`${base}/sessions/${sid}`);
    await expect(page.locator('[data-testid="session-page"]')).toBeVisible();
    // PH2-SES-A: the outcome is the point of the page, so it is open on a phone; the rest start closed.
    await expect(page.locator('[data-testid="session-sec-outcome"]')).toHaveAttribute("open", /.*/);
    await expect(page.locator('[data-testid="session-sec-slate"][open], [data-testid="session-sec-comments"][open]')).toHaveCount(0);
    // The seeded session touched no file: no empty section for it, one line names what is missing.
    await expect(page.locator('[data-testid="session-sec-files"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="session-nothing-recorded"]')).toContainText("files");
    const overflow = await page.evaluate(
      () => document.documentElement.scrollWidth > window.innerWidth,
    );
    expect(overflow).toBe(false);
  });

  test("the Worklog has the subagents in the row of their session, and its page names them", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1280, height: 844 });
    const base = `http://127.0.0.1:${PORT}`;
    const root = "spec-a4-root-0001";
    const child1 = "spec-a4-child-001";
    const child2 = "spec-a4-child-002";
    await seedSession(page, base, root, {
      prompt: "root session",
      then: "now check it",
      closing: "Done.",
    });
    await seedSession(page, base, child1, {
      prompt: "child one",
      closing: "Done.",
      parent: root,
      root,
    });
    await seedSession(page, base, child2, {
      prompt: "child two",
      closing: "Done.",
      parent: root,
      root,
    });
    await waitForList(
      page,
      base,
      (sessions) => {
        const r = sessions.find((s) => s.session_id === root);
        return r !== undefined && r.child_count === 2;
      },
      "root must surface with child_count 2",
    );

    await page.goto(`${base}/sessions?days=1&project=a4`);
    const item = (sid: string) => page.locator(`[data-testid="worklog-item"][data-session-id="${sid}"]`);
    await expect(item(root)).toBeVisible({ timeout: 10_000 });
    await expect(item(child1)).toHaveCount(0);
    await expect(item(child2)).toHaveCount(0);
    // They are part of that conversation: not among the short runs either (another test may have left some).
    const short = page.locator('[data-testid="worklog-short"] > summary');
    if ((await short.count()) > 0) {
      await short.click();
      await expect(page.locator('[data-testid="worklog-item"][data-short]').first()).toBeVisible();
    }
    await expect(item(child1)).toHaveCount(0);
    await expect(item(child2)).toHaveCount(0);
    await expect(item(root)).toHaveCount(1);

    await item(root).locator('[data-testid="worklog-row"]').click();
    await expect(page).toHaveURL(new RegExp(`/sessions/${root}$`));
    const names = page.locator('[data-testid="session-child-link"]');
    await expect(names).toHaveCount(2);
    for (const child of [child1, child2]) {
      await expect(page.locator(`[data-testid="session-child-link"][href="/sessions/${child}"]`)).toBeVisible();
    }
  });

  test("no terminal button, and no error, when the terminal is disabled", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1280, height: 844 });
    const base = `http://127.0.0.1:${PORT}`;
    const sid = "spec-a4-page-0003";
    await seedSession(page, base, sid, {
      prompt: "terminal check",
      closing: "Done.",
    });
    await waitForList(
      page,
      base,
      (sessions) => sessions.some((s) => s.session_id === sid),
      "session must surface in /api/sessions",
    );
    await page.goto(`${base}/sessions/${sid}`);
    await expect(page.locator('[data-testid="session-page"]')).toBeVisible();
    await expect(page.locator('[data-testid="session-more"]')).toBeVisible();
    await expect(page.locator('[data-testid="continue-in-terminal"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="session-page"] [role="alert"]')).toHaveCount(0);
  });
});
