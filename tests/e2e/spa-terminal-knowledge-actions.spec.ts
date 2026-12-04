import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// KNOWACT — Remember + Flag in the terminal Knowledge tab, the daemon mocked
// at the network edge. Desktop rail and the 390x844 sheet.

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

const json = (body: unknown, status = 200) => ({
  status,
  contentType: status >= 400 ? "application/problem+json" : "application/json",
  body: JSON.stringify(body),
});

interface Seen {
  remember: Array<Record<string, unknown>>;
  flags: Array<Record<string, unknown>>;
}

// A BINDFIX-era terminal: bound to a captured session AND carrying its own cwd, whose folder
// name is what the composer reads the project from. Registered after installFakeTerminal so it
// wins over the fixture's `/synthetic` cwd.
async function bindTerminal(page: Page, cwd: string): Promise<void> {
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill(
      json({
        terms: [
          {
            id: TERM_ID,
            harness: "omp",
            cwd,
            started_unix: 1760000000,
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
            session_id: SID,
            state: "working",
            blocked: false,
          },
        ],
      }),
    );
  });
}

async function mockDaemon(page: Page, opts: { ingestStatus?: number; openFlag?: boolean; slug?: string } = {}): Promise<Seen> {
  const seen: Seen = { remember: [], flags: [] };
  const kb = (name: string, memory_scope: string | null) => ({
    name, path: `/x/${name}`, doc_count: 1, last_index_at: null, memory_scope,
    default_search_category: null, code_url: null, embedding_model: null,
  });
  await page.route(/\/api\/kbs(\?.*)?$/, (r) => r.fulfill(json([kb("memory", "global"), kb("proj", null)])));
  await page.route(new RegExp(`/api/sessions/${SID}(\\?.*)?$`), (r) =>
    r.fulfill(json({ project_key: `-w-${opts.slug ?? "proj"}`, project_slug: opts.slug ?? "proj", first_user_prompt: "do the thing" })),
  );
  await page.route(new RegExp(`/api/sessions/${SID}/recalls`), (r) =>
    r.fulfill(json({ recalls: [{ kb: "mem", id: "a", title: "ranked memory", source_relative: "m/a.html", used: false, pos: 2 }] })),
  );
  await page.route(new RegExp(`/api/sessions/${SID}/memories`), (r) => r.fulfill(json({ memories: [] })));
  await page.route(new RegExp(`/api/sessions/${SID}/research`), (r) => r.fulfill(json({ research: [] })));
  await page.route(/\/api\/sessions\/recollect/, (r) => r.fulfill(json({ ms: 1, sessions: [] })));
  await page.route(/\/api\/memory\/recall/, (r) => r.fulfill(json({ ms: 1, hits: [] })));
  await page.route(/\/api\/kb\/memory\/artifacts$/, async (r) => {
    seen.remember.push(JSON.parse(r.request().postData() ?? "{}") as Record<string, unknown>);
    if (opts.ingestStatus && opts.ingestStatus >= 400) await r.fulfill(json({ title: "Server error", detail: "index busy" }, opts.ingestStatus));
    else await r.fulfill(json({ id: "n1", path: "m/n1.html" }, 201));
  });
  await page.route(/\/api\/kb\/mem\/reviews\?/, (r) =>
    r.fulfill(json({ comments: opts.openFlag ? [{ comment_id: "c0", body: "[kb-flag] earlier" }] : [] })),
  );
  await page.route(/\/api\/kb\/mem\/review\/a\/comments$/, async (r) => {
    seen.flags.push(JSON.parse(r.request().postData() ?? "{}") as Record<string, unknown>);
    await r.fulfill(json({ id: "c1" }, 201));
  });
  return seen;
}

async function openKnowledge(page: Page, phone: boolean): Promise<void> {
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  if (phone) await page.locator('[data-testid="term-sheet-handle"]').click();
  await page.locator('[data-testid="term-tab-knowledge"]').click();
  await expect(page.locator('[data-testid="knowledge-rail"]')).toBeVisible({ timeout: 15_000 });
}

for (const phone of [false, true]) {
  test.describe(`KNOWACT Knowledge actions (${phone ? "phone 390x844" : "desktop"})`, () => {
    test.use(phone ? { viewport: { width: 390, height: 844 } } : {});

    for (const c of [
      { name: "project-linked", cwd: "/w/proj", target: "Will save to memory, linked to proj", linked: ["proj"], global: false },
      { name: "plain global (explicit acknowledgement)", cwd: "/w/elsewhere", target: "Will save to memory (global, visible in every project)", linked: [], global: true },
    ]) {
      test(`Remember posts a session-linked ${c.name} memory and clears the draft`, async ({ page }) => {
        await installFakeTerminal(page, { total: 300, seedLines: 100 });
        await admit(page);
        await bindTerminal(page, c.cwd);
        const seen = await mockDaemon(page, { slug: c.cwd.split("/").pop() });
        await openKnowledge(page, phone);
        await expect(page.locator('[data-testid="kn-remember-target"]')).toHaveText(c.target);
        const save = page.locator('[data-testid="kn-remember-save"]');
        await expect(save).toBeDisabled();
        await page.locator('[data-testid="kn-remember-text"]').fill("a durable fact");
        await page.locator('[data-testid="kn-remember-summary"]').fill("fact summary");
        if (c.global) {
          await expect(save).toBeDisabled();
          await page.locator('[data-testid="kn-remember-global-ack"]').check();
        }
        await expect(save).toBeEnabled();
        if (phone) {
          for (const id of ["kn-remember-save", "kn-remember-summary"]) {
            expect((await page.locator(`[data-testid="${id}"]`).boundingBox())?.height ?? 0, id).toBeGreaterThanOrEqual(44);
          }
          for (const id of ["kn-remember-text", "kn-remember-summary"]) {
            const fs = await page.locator(`[data-testid="${id}"]`).evaluate((e) => parseFloat(getComputedStyle(e).fontSize));
            expect(fs, id).toBeGreaterThanOrEqual(16);
          }
        }
        await save.click();
        await expect.poll(() => seen.remember.length).toBe(1);
        expect(seen.remember[0]).toMatchObject({
          body: "a durable fact",
          summary: "fact summary",
          session_id: SID,
          linked_kbs: c.linked,
          global: c.global,
          author: "you",
        });
        await expect(page.locator('[data-testid="kn-remember-text"]')).toHaveValue("");
      });
    }

    test("a refused Remember shows the error and keeps the draft", async ({ page }) => {
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await admit(page);
      await bindTerminal(page, "/w/proj");
      const seen = await mockDaemon(page, { ingestStatus: 500 });
      await openKnowledge(page, phone);
      await expect(page.locator('[data-testid="kn-remember-target"]')).toBeVisible();
      await page.locator('[data-testid="kn-remember-text"]').fill("keep this");
      await page.locator('[data-testid="kn-remember-summary"]').fill("kept");
      await page.locator('[data-testid="kn-remember-save"]').click();
      await expect.poll(() => seen.remember.length).toBe(1);
      await expect(page.getByText("index busy")).toBeVisible();
      await expect(page.locator('[data-testid="kn-remember-text"]')).toHaveValue("keep this");
    });

    test("Flag files a [kb-flag] comment from the keyboard and marks the row", async ({ page }) => {
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await admit(page);
      const seen = await mockDaemon(page);
      await openKnowledge(page, phone);
      const flag = page.locator('[data-testid="kn-lane-injected"] [data-testid="kn-flag"]');
      await flag.focus();
      await page.keyboard.press("Enter");
      const reason = page.locator('[data-testid="kn-flag-reason"]');
      await expect(reason).toBeFocused();
      if (phone) {
        for (const id of ["kn-flag-submit", "kn-flag-cancel", "kn-flag-reason"]) {
          expect((await page.locator(`[data-testid="${id}"]`).boundingBox())?.height ?? 0, id).toBeGreaterThanOrEqual(44);
        }
        const fs = await reason.evaluate((e) => parseFloat(getComputedStyle(e).fontSize));
        expect(fs).toBeGreaterThanOrEqual(16);
      }
      await expect(page.locator('[data-testid="kn-flag-submit"]')).toBeDisabled();
      await reason.fill("out of date");
      await page.keyboard.press("Enter");
      await expect.poll(() => seen.flags.length).toBe(1);
      expect(String(seen.flags[0].body)).toBe("[kb-flag] out of date");
      await expect(page.locator('[data-testid="kn-lane-injected"] [data-testid="kn-flagged"]')).toHaveText("Flagged");
    });

    test("KNOWMIN: the Flagged chip survives a trip to the Conversation tab and back", async ({ page }) => {
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await admit(page);
      const seen = await mockDaemon(page);
      await openKnowledge(page, phone);
      await page.locator('[data-testid="kn-lane-injected"] [data-testid="kn-flag"]').click();
      await page.locator('[data-testid="kn-flag-reason"]').fill("out of date");
      await page.locator('[data-testid="kn-flag-submit"]').click();
      await expect(page.locator('[data-testid="kn-lane-injected"] [data-testid="kn-flagged"]')).toHaveText("Flagged");
      await page.locator('[data-testid="term-tab-conversation"]').click();
      await expect(page.locator('[data-testid="knowledge-rail"]')).toHaveCount(0);
      await page.locator('[data-testid="term-tab-knowledge"]').click();
      await expect(page.locator('[data-testid="kn-lane-injected"] [data-testid="kn-flagged"]')).toHaveText("Flagged");
      expect(seen.flags).toHaveLength(1);
    });

    test("KNOWMIN: Save stays disabled, with no POST, until the session card answers", async ({ page }) => {
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await admit(page);
      await bindTerminal(page, "/w/proj");
      const seen = await mockDaemon(page, { slug: "proj" });
      let release: () => void = () => {};
      const gate = new Promise<void>((r) => {
        release = r;
      });
      await page.route(new RegExp(`/api/sessions/${SID}/card(\\?.*)?$`), async (r) => {
        await gate;
        await r.fulfill(json({ schema: "kb-session-card/1", summary: { project_slug: "proj" } }));
      });
      await openKnowledge(page, phone);
      const save = page.locator('[data-testid="kn-remember-save"]');
      // While the bound session's project is unresolved there is no form at all: no Save, no inputs, no POST.
      await expect(page.locator('[data-testid="kn-state-remember-loading"]')).toBeVisible();
      await expect(save).toHaveCount(0);
      await expect(page.locator('[data-testid="kn-remember-text"]')).toHaveCount(0);
      expect(seen.remember).toHaveLength(0);
      release();
      await expect(page.locator('[data-testid="kn-remember-target"]')).toBeVisible();
      await expect(save).toBeDisabled();
      expect(seen.remember).toHaveLength(0);
    });

    test("Flag on an already-flagged memory writes nothing", async ({ page }) => {
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await admit(page);
      const seen = await mockDaemon(page, { openFlag: true });
      await openKnowledge(page, phone);
      await page.locator('[data-testid="kn-lane-injected"] [data-testid="kn-flag"]').click();
      await page.locator('[data-testid="kn-flag-reason"]').fill("again");
      await page.locator('[data-testid="kn-flag-submit"]').click();
      await expect(page.getByText("Already flagged")).toBeVisible();
      expect(seen.flags).toHaveLength(0);
    });
  });
}
