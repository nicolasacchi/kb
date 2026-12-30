import { test, expect, type Locator, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { openTermMore } from "./fixtures/term-more";
import { SETTLE, boxesOf, type Box } from "./fixtures/boxes";
import { agentsAnswer, mockAgents } from "./fixtures/agents-mock";

// VIS2 -- the second visual pass on the web terminal. The BSNAP goldens pin the
// pixels; these geometry and DOM assertions pin each defect those goldens
// showed (V1 rail tabs, V2 Now link, V3 hub row actions, V4 phone grip, V6
// header fold, V7 duplicate "live"; V5 lives in spa-terminal-visual.spec.ts).
// Every read is synthetic. CHROMIUM only.

const T0 = Math.floor(Date.now() / 1000);
const id = (t: string) => `[data-testid="${t}"]`;
const TABS = ["now", "conversation", "agents", "changes", "files", "knowledge", "board", "commands"] as const;

async function box(page: Page | Locator, selector?: string): Promise<Box> {
  const loc = selector === undefined ? (page as Locator) : (page as Page).locator(selector);
  const b = await loc.first().boundingBox();
  expect(b, `${selector ?? "locator"} has a box`).not.toBeNull();
  return b!;
}

const inside = (inner: Box, outer: Box, tol = 0.5): boolean =>
  inner.x >= outer.x - tol &&
  inner.y >= outer.y - tol &&
  inner.x + inner.width <= outer.x + outer.width + tol &&
  inner.y + inner.height <= outer.y + outer.height + tol;

const json = (page: Page, url: string | RegExp, body: unknown) =>
  page.route(url, (r) => r.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) }));

const slatePost = (seq: number, kind: string, over: Record<string, unknown> = {}) => ({
  seq,
  id: `p${seq}`,
  kind,
  line: `synthetic ${kind} ${seq}`,
  who: { origin: "agent", harness: "claude", session_short: "zzzz", tag: "claude/zzzz" },
  age_secs: 240,
  tier: "whole",
  marks: 0,
  pinned: false,
  contested: false,
  body: null,
  marks_by: [],
  has_sketch: false,
  ...over,
});

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

/** Three status chips (model, ctx, cost): enough to press the header at 1280 with the rail open. */
async function mockTerminal(page: Page): Promise<void> {
  await admit(page);
  await json(page, "**/api/kbs", [{ name: "mem", path: "/synthetic", doc_count: 1, last_index_at: null, code_url: null }]);
  await json(page, new RegExp(`/api/sessions/${SID}$`), {
    id: "synthetic",
    kb: "mem",
    artifact_id: "synthetic",
    session_id: SID,
    started_at: T0 - 900,
    ended_at: T0 - 120,
    source_relative: "sessions/synthetic-vis2.html",
    project_slug: "demo",
    memory_ids: [],
    segment_chain: [],
    continued_in: [],
    checks: [],
  });
  await json(page, /\/api\/slates\/demo\?view=board/, {
    slug: "demo",
    head_seq: 7,
    topics: [],
    folded_found_idea: 0,
    sections: {
      now: [],
      warn: [],
      hand: [],
      ask: [slatePost(4, "ask", { line: "synthetic question for the operator", to: "you", answers: 0 })],
      take: [],
      found_idea: [],
      tried: [],
    },
  });
  await json(page, "**/api/sessions/live-status", {
    sessions: [
      {
        session_id: SID,
        harness: "claude",
        holder: "agent",
        state: "working",
        source: "hook",
        confidence: "observed",
        since_unix: T0 - 120,
        since_secs: 120,
        resume: "claude -r synthetic",
        term: TERM_ID,
        blocked: false,
        last_tool: "Edit",
        last_tool_at: T0 - 20,
        status: { model: "claude-opus-4-8", context_pct: 42, cost_usd: 12.34 },
      },
    ],
  });
}

async function openShell(page: Page, layout: "desktop" | "phone", tab = "now"): Promise<Awaited<ReturnType<typeof installFakeTerminal>>> {
  // The card names the project the mocked detail names (the rail reads it off the card).
  const stats = await installFakeTerminal(page, { total: 300, seedLines: 100, project: "demo" });
  await mockTerminal(page);
  await page.addInitScript((t) => {
    localStorage.setItem("kb:prefs", JSON.stringify({ theme: "dark" }));
    localStorage.setItem("kb-term-rail-open", "1");
    localStorage.setItem("kb-term-rail-tab", t);
  }, tab);
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  await expect(page.locator(id("term-shell"))).toHaveAttribute("data-kb-term-layout", layout, { timeout: 20_000 });
  const vp = layout === "phone" ? "[data-kb-term-viewport]" : "[data-kb-term]";
  await expect(page.locator(vp)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  return stats;
}

for (const vp of [
  { w: 1280, h: 720 },
  { w: 1440, h: 900 },
]) {
  test.describe(`VIS2 desktop ${vp.w}x${vp.h}`, () => {
    test.use({ viewport: { width: vp.w, height: vp.h }, reducedMotion: "reduce" });

    // V1: all eight tabs are visible inside the rail at once, whichever is open, with and without a count, at the
    // narrowest and the widest rail. No sideways scroll, no name cut off, no count on another tab.
    for (const width of [300, 340]) {
      for (const running of [true, false]) {
        test(`V1 all eight rail tabs sit side by side in a ${width} px rail, ${running ? "with" : "without"} agents at work`, async ({ page }) => {
          await mockAgents(page, agentsAnswer(running ? "workflow-open" : "workflow-completed"));
          await openShell(page, "desktop");
          await page.addStyleTag({ content: `.kb-termshell__body { grid-template-columns: minmax(0, 1fr) ${width}px !important; }` });
          await expect(page.locator(id("term-tab-agents"))).toHaveAccessibleName(running ? "Agents, 5 running" : "Agents", { timeout: 20_000 });
          await expect(page.locator(id("term-tab-board"))).toHaveAccessibleName("Board, 1 pending", { timeout: 20_000 });
          const boxes = Object.fromEntries(TABS.map((t) => [t, id(`term-tab-${t}`)]));
          for (const open of TABS) {
            await page.locator(id(`term-tab-${open}`)).click();
            await expect(page.locator(id(`term-tab-${open}`))).toHaveAttribute("aria-selected", "true");
            // TERMUI: "Shrink panels" shares the strip's line, after the last tab, inside the rail and over no tab.
            await expect(async () => {
              const { rail, shrink, ...tab } = await boxesOf(page, { rail: ".kb-termshell__rail", shrink: id("term-rail-shrink"), ...boxes }, { first: true });
              expect(Math.abs(rail.width - width), `the rail is ${rail.width} px`).toBeLessThanOrEqual(1);
              const row = Object.values(tab);
              for (const [t, b] of Object.entries(tab)) {
                expect(inside(b, rail), `${open} open: tab ${t} ${JSON.stringify(b)} inside rail ${JSON.stringify(rail)}`).toBe(true);
                expect(b.width, `${open} open: tab ${t} is wide enough to press`).toBeGreaterThanOrEqual(23.5);
                expect(b.x + b.width, `${open} open: tab ${t} ends before the shrink control`).toBeLessThanOrEqual(shrink.x + 0.5);
                expect(Math.abs(b.y - row[0].y), `${open} open: tab ${t} is in the one row`).toBeLessThanOrEqual(0.5);
              }
              expect(inside(shrink, rail), `shrink ${JSON.stringify(shrink)} inside rail ${JSON.stringify(rail)}`).toBe(true);
            }).toPass(SETTLE);
            const cut = await page.locator(".kb-panel__tabs").evaluate((el) => {
              const label = el.querySelector(".kb-panel__tab-label")!;
              const off = [...el.querySelectorAll(".kb-panel__badge")].filter((b) => {
                const [n, t] = [b.getBoundingClientRect(), b.closest(".kb-panel__tab")!.getBoundingClientRect()];
                return n.left < t.left - 0.5 || n.right > t.right + 0.5;
              });
              return { strip: el.scrollWidth - el.clientWidth, label: label.scrollWidth - label.clientWidth, name: label.textContent, off: off.length };
            });
            expect(cut, `${open} open`).toEqual({ strip: 0, label: 0, name: open[0].toUpperCase() + open.slice(1), off: 0 });
          }
        });
      }
    }

    // V2: Open in Board is a small link on the asks header row.
    test("V2 Open in Board is a quiet link on the section's header row", async ({ page }) => {
      await openShell(page, "desktop");
      await page.locator(id("term-tab-now")).click();
      const link = page.locator(id("now-open-board"));
      await expect(link).toBeVisible({ timeout: 25_000 });
      await expect(async () => {
        const parts = { lb: id("now-open-board"), sec: id("now-sec-asks"), head: `${id("now-sec-asks")} .kb-nowrail__sechead` };
        const { lb, sec, head } = await boxesOf(page, parts, { first: true });
        expect(lb.width, "not a full-width box").toBeLessThan(sec.width * 0.5);
        expect(inside(lb, head), `link ${JSON.stringify(lb)} inside header ${JSON.stringify(head)}`).toBe(true);
      }).toPass(SETTLE);
    });
  });
}

test.describe("VIS2 header (desktop 1280x720, rail open)", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  // V6: the status chips are whole; the verbs fold into More and still work.
  test("V6 chips are not truncated with the rail open; Fit, Find and Full screen live in More", async ({ page }) => {
    await openShell(page, "desktop");
    const chips = page.locator(".kb-term__bar .kb-term__schip");
    await expect(chips).toHaveCount(3, { timeout: 25_000 });
    await expect
      .poll(
        () => chips.evaluateAll((els) => els.filter((e) => e.scrollWidth > e.clientWidth).map((e) => e.textContent)),
        { message: "no chip is ellipsized", timeout: 10_000 },
      )
      .toEqual([]);
    // The chip shows its value; where the value came from follows as visually hidden text (and is its title).
    const ctx = page.locator('.kb-term__schip[data-chip="context"]');
    expect(await ctx.evaluate((el) => [...el.childNodes].filter((n) => !(n instanceof Element && n.classList.contains("kb-term__sr"))).map((n) => n.textContent ?? "").join("").trim())).toBe("ctx 42%");
    await expect(ctx.locator(".kb-term__sr")).toContainText("Context window used");
    // DK-TERM-A: the menu always has these verbs as rows (the bar's copy folds away under width pressure).
    await openTermMore(page);
    const body = page.locator(".kb-menu__surface");
    for (const t of ["kb-term-more-fit", "kb-term-more-find", "kb-term-more-fullscreen"]) {
      await expect(body.locator(id(t))).toBeVisible();
    }
    await body.locator(id("kb-term-more-fullscreen")).click();
    await expect(page.locator("[data-kb-term-fullscreen]")).toHaveCount(1);
  });

  // V7: no "live" word in the header. A lost connection is the state's own word, and the caption adds when.
  test("V7 the bar never repeats live as a word; a lost connection reads reconnecting, and the caption says when", async ({ page }) => {
    const stats = await openShell(page, "desktop");
    // TERMUI: the state is a pill of mark + run word ("working" here, "idle" for a quiet terminal); the
    // connection phase "live" is still said nowhere in text, and the word is said exactly once.
    const state = page.locator(id("kb-term-state"));
    await expect(state).toHaveText("working", { timeout: 25_000 });
    // What the bar SHOWS: the chips' visually hidden provenance ("... the last live-status poll ...") is not on it.
    const live = await page.locator(id("kb-term-bar")).evaluate((bar) => {
      const copy = bar.cloneNode(true) as HTMLElement;
      for (const sr of copy.querySelectorAll(".kb-term__sr")) sr.remove();
      document.body.append(copy);
      const text = copy.innerText;
      copy.remove();
      return text;
    });
    expect(live.match(/\blive\b/gi) ?? [], `bar text ${JSON.stringify(live)}`).toHaveLength(0);
    expect(live.match(/\bworking\b/gi) ?? [], `bar text ${JSON.stringify(live)}`).toHaveLength(1);
    await expect(page.locator(`${id("kb-term-state")} [role="img"]`)).toBeVisible();
    await expect(page.locator(id("kb-term-caption"))).toHaveCount(0);
    stats.refuse(503);
    stats.dropNow();
    await expect(state).toHaveText("reconnecting", { timeout: 20_000 });
    await expect(page.locator(id("kb-term-caption"))).toHaveText(/^in \d+s/);
  });
});

test.describe("VIS2 hub row actions (desktop 1280x720)", () => {
  test.use({ viewport: { width: 1280, height: 720 }, reducedMotion: "reduce" });

  const term = (tid: string, o: Record<string, unknown> = {}) => ({
    id: tid,
    harness: "omp",
    cwd: "/synthetic",
    started_unix: T0 - 3600,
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
    ...o,
  });

  // V3: actions fill the row, are 36 px squares, the pin glyph is 14 px, pressed is visible.
  test("V3 the row actions are centred on the row, 36 px square, with a visible pressed pin", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.route("**/api/terms", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ terms: [term(TERM_ID), term("t-vis2-b", { harness: "claude", cwd: "/synthetic/alpha" })] }),
      });
    });
    await page.route(/\/api\/sessions\?/, (route) =>
      route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ sessions: [], next_cursor: null }) }),
    );
    await page.goto(`${BASE}/terminals`);
    await expect(page.locator(id("hub-item"))).toHaveCount(2, { timeout: 20_000 });
    const items = page.locator(id("hub-item"));
    for (let i = 0; i < 2; i += 1) {
      await expect(async () => {
        const parts = {
          item: ":scope",
          row: id("hub-row"),
          "hub-pin": id("hub-pin"),
          "hub-actions-menu": id("hub-actions-menu"),
          "kb-term-end": id("kb-term-end"),
        };
        const { item, row, ...actions } = await boxesOf(items.nth(i), parts, { first: true });
        for (const [t, b] of Object.entries(actions)) {
          expect(b.y, `${t} top inside item`).toBeGreaterThanOrEqual(item.y - 0.5);
          expect(b.y + b.height, `${t} bottom inside item`).toBeLessThanOrEqual(item.y + item.height + 0.5);
          expect(Math.abs(b.y + b.height / 2 - (row.y + row.height / 2)), `${t} is centred on the row card`).toBeLessThanOrEqual(1.5);
          expect(b.height, `${t} is 36 px tall`).toBe(36);
        }
        for (const t of ["hub-pin", "hub-actions-menu"] as const) expect(actions[t].width, `${t} is square`).toBe(36);
      }).toPass(SETTLE);
      const svg = await box(items.nth(i).locator(`${id("hub-pin")} svg`));
      expect(svg.width, "pin icon at the standard size").toBeGreaterThanOrEqual(14);
      // Each action says which terminal it is for: three buttons, one name.
      const names = await Promise.all(
        ["hub-pin", "kb-term-end", "hub-actions-menu"].map((t) => items.nth(i).locator(id(t)).evaluate((el) => el.getAttribute("aria-label") ?? "")),
      );
      const who = names[0].replace(/^Pin /, "");
      expect(who).not.toBe("");
      expect(names).toEqual([`Pin ${who}`, `End ${who}`, `Actions for ${who}`]);
    }
    await items.first().locator(id("hub-pin")).click();
    const pressed = page.locator(`${id("hub-pin")}[aria-pressed="true"]`);
    await expect(pressed).toHaveCount(1);
    const colour = (l: Locator) => l.evaluate((el) => getComputedStyle(el).borderTopColor);
    const unpressed = page.locator(`${id("hub-pin")}[aria-pressed="false"]`).first();
    // Poll: the border may still be transitioning right after the click.
    await expect
      .poll(async () => (await colour(pressed)) !== (await colour(unpressed)), { message: "a pressed pin has its own border colour" })
      .toBe(true);
  });
});

for (const vp of [
  { w: 360, h: 640 },
  { w: 390, h: 844 },
]) {
  test.describe(`VIS2 phone ${vp.w}x${vp.h}`, () => {
    test.use({ viewport: { width: vp.w, height: vp.h }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

    // V4: the collapsed grip clears the Drive dock and the header row.
    test("V4 the collapsed grip overlaps no Drive dock or header control", async ({ page }) => {
      await openShell(page, "phone");
      await expect(page.locator(id("kb-drive"))).toBeVisible({ timeout: 15_000 });
      await expect(page.locator(id("term-sheet-handle"))).toHaveAttribute("aria-expanded", "false");
      const hits = await page.evaluate(() => {
        const g = document.querySelector('[data-testid="term-sheet-handle"]')!.getBoundingClientRect();
        const bad: string[] = [];
        const scope = document.querySelectorAll('[data-testid="kb-drive"] *, .kb-term-phone__bar *');
        scope.forEach((el) => {
          const r = el.getBoundingClientRect();
          if (r.width === 0 || r.height === 0) return;
          const hit = r.left < g.right && g.left < r.right && r.top < g.bottom && g.top < r.bottom;
          if (hit) bad.push(`${el.tagName.toLowerCase()}[${el.getAttribute("data-testid") ?? el.className}]`);
        });
        return bad;
      });
      expect(hits, "grip overlaps").toEqual([]);
    });

    // V1 on the phone: the sheet's tabs are all inside the sheet, in one row, each a finger wide; the open one's name
    // stands in the handle's row.
    test("V1 all eight sheet tabs sit in one row of the open sheet", async ({ page }) => {
      await mockAgents(page, agentsAnswer("workflow-open"));
      await openShell(page, "phone", "agents");
      await page.locator(id("term-sheet-handle")).click();
      await expect(page.locator(id("term-tab-agents"))).toBeVisible();
      await expect(page.locator(".kb-panel__handle-name")).toHaveText("Agents");
      await expect(page.locator(id("term-tab-agents"))).toHaveAccessibleName("Agents, 5 running", { timeout: 20_000 });
      // The sheet opens with a transition: a box read mid-flight is the grip-height sheet while the
      // tabs are read a moment later at their final place. Retry until one consistent reading holds.
      await expect(async () => {
        const sheet = await box(page, id("term-sheet"));
        const top = (await box(page, id("term-tab-now"))).y;
        for (const t of TABS) {
          const b = await box(page, id(`term-tab-${t}`));
          expect(inside(b, sheet, 1), `tab ${t} ${JSON.stringify(b)} inside sheet ${JSON.stringify(sheet)}`).toBe(true);
          expect(Math.abs(b.y - top), `tab ${t} is in the one row`).toBeLessThanOrEqual(0.5);
          expect(b.height, `tab ${t} height`).toBeGreaterThanOrEqual(44);
          expect(b.width, `tab ${t} width`).toBeGreaterThanOrEqual(44);
        }
      }).toPass({ timeout: 10_000 });
      const strip = await page.locator(".kb-panel__tabs").evaluate((el) => ({ sw: el.scrollWidth, cw: el.clientWidth }));
      expect(strip.sw).toBeLessThanOrEqual(strip.cw);
    });
  });
}

test.describe("VIS2 phone 320x640", () => {
  test.use({ viewport: { width: 320, height: 640 }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

  test("V1 the eight sheet tabs share a narrow phone with no sideways scroll", async ({ page }) => {
    await openShell(page, "phone", "agents");
    await page.locator(id("term-sheet-handle")).click();
    await expect(page.locator(id("term-tab-commands"))).toBeVisible();
    await expect(async () => {
      const sheet = await box(page, id("term-sheet"));
      for (const t of TABS) expect(inside(await box(page, id(`term-tab-${t}`)), sheet, 1), `tab ${t} inside the sheet`).toBe(true);
    }).toPass({ timeout: 10_000 });
    const over = await page.locator(id("term-sheet")).evaluate((el) => Math.max(el.scrollWidth - el.clientWidth, ...[...el.querySelectorAll(".kb-panel__tabs, .kb-termshell__panel")].map((x) => x.scrollWidth - x.clientWidth)));
    expect(over).toBeLessThanOrEqual(0);
  });
});
