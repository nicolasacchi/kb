import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// CONVRESEND - put an earlier prompt or answer excerpt back into THIS terminal
// from the Conversation tab. The daemon's view / session-detail / prompts
// routes are mocked (synthetic text only); the terminal is the fake tap with
// its Drive routes. Proof points: Paste prompt is ONE POST /paste whose body is
// {text} only (no `enter` key, never an /enter), the text is the FULL prompt
// re-read from the one-turn window (not the 160-char row preview) flattened to
// one line, the URL never changes; blocked disables with a caption and sends
// nothing; Save to queue posts the raw multi-line text; on the phone sheet the
// buttons are 44 px and a tap leaves focus where it was. CHROMIUM only.

const FULL_PROMPT = [`synthetic first line ${"x".repeat(200)}`, "synthetic second line", "synthetic third line"].join("\n");
const FLAT_PROMPT = FULL_PROMPT.replace(/\s*\n\s*/g, " ");
const ANSWER = "synthetic answer for turn 3";

const ROWS = [1, 2, 3].map((n) => ({
  n,
  id: `t-00000000000${n}`,
  ts: null,
  prompt: n === 2 ? FLAT_PROMPT.slice(0, 160) : `synthetic prompt ${n}`,
  answer: n === 3 ? ANSWER : null,
  asks: [],
  commits: [],
  files_touched: 0,
  errors: 0,
  subagents: { n: 0, errors: 0 },
}));

interface Seen {
  turnReads: string[];
  prompts: { method: string; body: unknown }[];
}

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

async function mockDaemon(page: Page): Promise<Seen> {
  const seen: Seen = { turnReads: [], prompts: [] };
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    const url = new URL(route.request().url());
    const fields = url.searchParams.get("fields");
    if (fields === "conversation") {
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          grammar: "session-view/1",
          session_id: SID,
          kb: "mem",
          artifact_id: "synthetic",
          turns_total: 3,
          conversation: {
            schema: "conversation/1",
            total: 3,
            from: 1,
            next_cursor: null,
            capture_gen: `${Math.floor(Date.now() / 1000)}-3`,
            unchanged: false,
            rows: ROWS,
          },
        }),
      });
    }
    if (fields === "turns") {
      seen.turnReads.push(url.searchParams.get("turns") ?? "");
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          grammar: "session-view/1",
          session_id: SID,
          turns: [{ id: "t-000000000002", ordinal: 2, role: "human", ts: null, sidechain: false, agent_id: null, items: [{ item: "Prose", text: FULL_PROMPT }], raw_lines: [] }],
        }),
      });
    }
    return route.fallback();
  });
  await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-resend.html", project_slug: "demo" }),
    }),
  );
  await page.route(/\/api\/term-prompts\/demo(\/q_[0-9a-f]+)?$/, async (route) => {
    const req = route.request();
    const method = req.method();
    seen.prompts.push({ method, body: req.postDataJSON() });
    const items = method === "POST" ? [{ id: "q_000000000001", text: String((req.postDataJSON() as { text: string }).text), created_at: 1, done_at: null, order: 0 }] : [];
    return route.fulfill({
      status: method === "POST" ? 201 : 200,
      contentType: "application/json",
      body: JSON.stringify({ project: "demo", rev: method === "POST" ? 1 : 0, items }),
    });
  });
  return seen;
}

async function openConversation(page: Page, phone: boolean): Promise<void> {
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  if (phone) await page.locator('[data-testid="term-sheet-handle"]').click();
  await page.locator('[data-testid="term-tab-conversation"]').click();
  await expect(page.locator('[data-testid="conv-row"]')).toHaveCount(3, { timeout: 20_000 });
}

type Drive = { op: string; json: Record<string, unknown> | null }[];

test.describe("CONVRESEND desktop 1280x720", () => {
  test.use({ viewport: { width: 1280, height: 720 } });

  test("Paste prompt is one /paste with the full flattened prompt and no enter; excerpt and queue save", async ({ page }) => {
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true, project: "demo" });
    await admit(page);
    const seen = await mockDaemon(page);
    await openConversation(page, false);
    const url = page.url();

    const row2 = page.locator('[data-testid="conv-row"]').nth(1);
    await row2.locator('[data-testid="conv-paste-prompt"]').click();
    await expect(row2.locator('[data-testid="conv-resend-note"]')).toHaveText(/^Sent as one line \(line breaks removed\) \(\d+ characters pasted\)$/);
    const drive = stats.drive as Drive;
    const pastes = drive.filter((d) => d.op === "paste");
    expect(pastes).toHaveLength(1);
    expect(pastes[0].json).toEqual({ text: FLAT_PROMPT });
    expect(Object.keys(pastes[0].json ?? {})).not.toContain("enter");
    expect(drive.filter((d) => d.op === "enter")).toHaveLength(0);
    expect(seen.turnReads).toEqual(["2..2"]);
    expect(page.url()).toBe(url);

    const row3 = page.locator('[data-testid="conv-row"]').nth(2);
    await row3.locator('[data-testid="conv-paste-excerpt"]').click();
    await expect(row3.locator('[data-testid="conv-resend-note"]')).toBeVisible();
    const after = (stats.drive as Drive).filter((d) => d.op === "paste");
    expect(after).toHaveLength(2);
    expect(after[1].json).toEqual({ text: ANSWER });
    expect(seen.turnReads).toEqual(["2..2"]);

    await row2.locator('[data-testid="conv-save-queue"]').click();
    await expect(row2.locator('[data-testid="conv-resend-note"]')).toHaveText("Saved to the queue");
    const posts = seen.prompts.filter((p) => p.method === "POST");
    expect(posts).toHaveLength(1);
    expect(posts[0].body).toEqual({ text: FULL_PROMPT });
    expect((stats.drive as Drive).filter((d) => d.op === "paste")).toHaveLength(2);
  });

  test("a blocked session disables the paste buttons with one caption and sends nothing", async ({ page }) => {
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true, project: "demo" });
    stats.setBlocked(true);
    await admit(page);
    await mockDaemon(page);
    await openConversation(page, false);

    await expect(page.locator('[data-testid="conv-resend-why"]')).toHaveCount(1);
    await expect(page.locator('[data-testid="conv-resend-why"]')).toHaveText("Session is waiting on you; answer it first");
    for (const b of await page.locator('[data-testid="conv-paste-prompt"]').all()) {
      await expect(b).toBeDisabled();
      await expect(b).toHaveAttribute("aria-disabled", "true");
    }
    await page.locator('[data-testid="conv-paste-prompt"]').first().click({ force: true });
    await page.waitForTimeout(300);
    expect((stats.drive as Drive).filter((d) => d.op === "paste")).toHaveLength(0);
  });
});

test.describe("CONVRESEND phone 390x844 coarse", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("buttons are 44 px and a tap keeps focus where it was", async ({ page }, testInfo) => {
    // Diagnostic only (FOCUSFLAKE): record who moves focus; attached to the report on failure.
    await page.addInitScript(() => {
      type Entry = { type: string; target: string; stack?: string; t: number };
      const log: Entry[] = [];
      (window as unknown as { __focusLog: Entry[] }).__focusLog = log;
      const name = (n: EventTarget | null): string => {
        const e = n as HTMLElement | null;
        return e && e.getAttribute ? `${e.tagName.toLowerCase()}[${e.getAttribute("data-testid") ?? ""}].${String(e.className ?? "").slice(0, 40)}` : String(n);
      };
      for (const m of ["focus", "blur"] as const) {
        const orig = HTMLElement.prototype[m];
        HTMLElement.prototype[m] = function (this: HTMLElement, ...a: []) {
          log.push({ type: `call-${m}`, target: name(this), stack: new Error().stack?.split("\n").slice(2, 7).join("\n"), t: performance.now() });
          return orig.apply(this, a);
        };
      }
      for (const t of ["focusin", "focusout", "mousedown", "pointerdown"]) {
        document.addEventListener(t, (e) => log.push({ type: t, target: name(e.target), t: performance.now() }), true);
      }
    });
    // Direct typing is on by default (PHIN3) and would mount a real input proxy ahead of the
    // stand-in below, so the refocus would land on that one. This test pins the stand-in.
    await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "0"));
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true, project: "demo" });
    await admit(page);
    await mockDaemon(page);
    await openConversation(page, true);

    const row2 = page.locator('[data-testid="conv-row"]').nth(1);
    // PHUICONV: Save to queue sits behind the row's More button on the phone.
    await row2.locator('[data-testid="conv-more"]').click();
    for (const id of ["conv-paste-prompt", "conv-save-queue"]) {
      const box = (await row2.locator(`[data-testid="${id}"]`).boundingBox())!;
      expect(box.height).toBeGreaterThanOrEqual(44);
      expect(box.width).toBeGreaterThanOrEqual(44);
    }
    // The terminal panel's modal Sheet takes focus when it mounts (ui/Sheet, focus on open). On a
    // fast run it mounted AFTER the tap and took focus from the stand-in (focus log of a failed
    // main run: paste refocus at 504 ms, `.kb-sheet` focus at 516 ms). Wait for it first.
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(1);
    // A stand-in for the phone input proxy (none is mounted with direct typing off): a tap must
    // leave focus on it, whether or not the paste refocuses it.
    await page.evaluate(() => {
      const ta = document.createElement("textarea");
      ta.setAttribute("data-kb-term-input", "");
      ta.setAttribute("data-testid", "fake-proxy");
      document.body.appendChild(ta);
      ta.focus();
    });
    const proxyFocused = () => page.evaluate(() => document.activeElement?.getAttribute("data-testid") === "fake-proxy");
    expect(await proxyFocused()).toBe(true);
    await row2.locator('[data-testid="conv-paste-prompt"]').tap();
    // PHONEMIN: a successful paste from the phone sheet drops it to its grip, so the in-row note is
    // gone with the tab; the paste itself and the proxy's focus are still pinned below.
    await expect(page.locator('[data-testid="term-sheet"]')).toHaveAttribute("data-open", "0");
    // Polled: the paste path hands focus back asynchronously, so a single read right after the
    // note appears raced it (failed on main twice while passing on PR runs).
    try {
      await expect.poll(proxyFocused).toBe(true);
    } catch (err) {
      const log = await page.evaluate(() => (window as unknown as { __focusLog: unknown[] }).__focusLog).catch(() => []);
      await testInfo.attach("focus-log.json", { body: JSON.stringify(log, null, 1), contentType: "application/json" });
      throw err;
    }
    expect((stats.drive as Drive).filter((d) => d.op === "paste")).toHaveLength(1);
  });
});
