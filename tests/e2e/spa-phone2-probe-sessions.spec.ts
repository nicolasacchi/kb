import { expect, test, type Page } from "./test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { BASE } from "./helpers";
import {
  SIZES,
  attachAggregate,
  boxOf,
  cornerSamples,
  cornerSummary,
  noHorizontalOverflow,
  probeSurface,
  sizeLabel,
  sweepTargets,
  type Region,
  type Row,
  type Size,
} from "./fixtures/phone2-probe";
import { cleanupPhone2, seedPhone2, type Phone2Seed } from "./fixtures/phone2-fixtures";

// PHUI2 unit 0b - sessions probe (web). The session page uses a seeded parent + subagent child; a part that
// cannot be seeded gives null rows.
//
// PH2-SES-A: the sessions and session-page surfaces ENFORCE the caps their rows own in
// `fixtures/phone2-caps.json` (owner SES-A, field `enforced`), plus the 44 px target sweep and no horizontal
// overflow. The slates cases moved to spa-phone2-probe-slates.spec.ts (SES-B).

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });
test.setTimeout(240_000); // many sizes x states per test; a slow seed must not cut a probe short

type CapRow = { surface: string; size: string; keyboard: string; region: string; owner: string; enforced: { h?: number; w?: number; y?: number } | null };
const CAPS = (JSON.parse(readFileSync(join(__dirname, "fixtures", "phone2-caps.json"), "utf8")).rows as CapRow[]).filter(
  (r) => r.owner === "SES-A",
);

/** Every SES-A cap row of `surface` at `size` whose region was measured must hold (a region that is absent is not a breach). */
function assertCaps(rows: Row[], surface: string, size: Size): void {
  for (const c of CAPS.filter((r) => r.surface === surface && r.size === sizeLabel(size) && r.keyboard === "closed")) {
    if (!c.enforced) continue;
    const r = rows.find((x) => x.surface === surface && x.size === c.size && x.keyboard === "closed" && x.region === c.region);
    const boxes = r?.boxes && r.boxes.length > 0 ? r.boxes : r?.box ? [r.box] : [];
    for (const b of boxes) {
      // Soft: a breach still fails the test, but the probe table is printed first so the numbers are in the log.
      if (c.enforced.h !== undefined) expect.soft(b.h, `${surface} ${c.size} ${c.region} height`).toBeLessThanOrEqual(c.enforced.h);
      if (c.enforced.w !== undefined) expect.soft(b.w, `${surface} ${c.size} ${c.region} width`).toBeLessThanOrEqual(c.enforced.w);
    }
  }
}

// Live beats so the sweep, overflow and cap checks cover the list of what runs: one blocked (with a permission
// reason) and one working session in two folders. Ended again in afterAll.
const LIVE_STAMP = Date.now();
const LIVE = [
  { sid: `e2e-p2probe-blocked-${LIVE_STAMP}`, dir: `p2probe-alpha-${LIVE_STAMP}` },
  { sid: `e2e-p2probe-working-${LIVE_STAMP}`, dir: `p2probe-beta-${LIVE_STAMP}` },
];
async function liveBeat(request: import("@playwright/test").APIRequestContext, sid: string, dir: string, event: string, detail?: object) {
  await request.post(`${BASE}/api/sessions/beat`, {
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
}

let seed: Phone2Seed | null = null;
test.beforeAll(async ({ playwright }) => {
  test.setTimeout(120_000);
  const request = await playwright.request.newContext();
  for (const l of LIVE) await liveBeat(request, l.sid, l.dir, "start").catch(() => undefined);
  await liveBeat(request, LIVE[0].sid, LIVE[0].dir, "blocked", { reason: "Claude needs your permission to use Bash", tool: "Bash" }).catch(() => undefined);
  seed = await seedPhone2(request).catch(() => null);
  console.log(`PHUI2-PROBE seed sessions: session=${seed?.session ? "ok" : "null"} slate=${seed?.slate ? seed.slate.kinds.join("+") : "null"} missing=${seed?.missing.join(",") || "none"}`);
  await request.dispose();
});
test.afterAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  for (const l of LIVE) await liveBeat(request, l.sid, l.dir, "end").catch(() => undefined);
  await cleanupPhone2(request, seed);
  await request.dispose();
});

const goto = (path: string, ready: string) => async (page: Page): Promise<void> => {
  await page.goto(`${BASE}${path}`);
  await page.locator(ready).first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
};

// The rows of the Worklog, and what may stand above the first of them, are held by spa-worklog.spec.ts over days that do
// not change; here it is the page as the daemon fills it.
const LIST: Record<string, Region> = {
  spine: { sel: ".kb-head" },
  "sessions page": { sel: '[data-testid="worklog-view"]' },
  "tab bar": { sel: ".kb-tabbar" },
};

test("sessions: the Worklog, its targets and nothing sideways", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "sessions",
    open: goto("/sessions", '[data-testid="worklog-row"], [data-testid="worklog-short"]'),
    regions: LIST,
    after: async (p, size, rs) => {
      const sz = `${size.width}x${size.height}`;
      const small = await sweepTargets(p, '[data-testid="worklog-view"]');
      console.log(`PHUI2-PROBE sweep sessions ${sz} ${small.length} boxes under 44: ${small.slice(0, 12).map((x) => `${x.sel} ${x.w}x${x.h}`).join("; ") || "none"}`);
      expect(small, `${sz} targets under 44 px`).toEqual([]);
      const over = await noHorizontalOverflow(p);
      console.log(`PHUI2-PROBE overflow sessions ${sz} ${over}`);
      expect(over, `${sz} horizontal overflow`).toBeLessThanOrEqual(0);
      // elementFromPoint at the corners and centre of each control hits that control.
      for (const sel of [
        '[data-testid="elsewhere-row"]',
        '[data-testid="worklog-days-7"]',
        '[data-testid="worklog-search-toggle"]',
        '[data-testid="worklog-row"]',
        '[data-testid="worklog-short"] > summary',
        '[data-testid="worklog-before"]',
      ]) {
        const c = await cornerSamples(p, sel, { scrollIntoView: true });
        console.log(`PHUI2-PROBE corners ${sz} ${sel} ${cornerSummary(c)}`);
        // A corner that falls outside a rounded control and lands on its plain container is not an overlap;
        // another interactive element (or nothing) on top is.
        const stolen = (c?.samples ?? []).filter((x) => x.hit === "none" || (x.hit === "other" && /^(a|button|input|select|summary|textarea)\b/.test(x.by)));
        expect(stolen, `${sz} ${sel} corners covered by another control`).toEqual([]);
      }
      assertCaps(rs, "sessions", size);
    },
  });
});

test("sessions: session page (subagent child)", async ({ page }, info) => {
  const sid = seed?.session?.child ?? "phone2-no-session";
  await probeSurface(page, info, {
    surface: "session-page",
    open: goto(`/sessions/${sid}`, '[data-testid="session-page"]'),
    regions: {
      spine: { sel: ".kb-head" },
      page: { sel: '[data-testid="session-page"]' },
      "title bar": { sel: '[data-testid="session-titlebar"]' },
      // Closed sections only: Outcome is open by default now and is measured as "open sections".
      sections: { sel: '[data-testid^="session-sec-"]:not([open])', all: true },
      "open sections": { sel: '[data-testid^="session-sec-"][open]', all: true },
    },
    after: async (p, size, rs) => {
      const sz = `${size.width}x${size.height}`;
      if (!seed?.session) return;
      const bar = boxOf(rs, "session-page", size, "title bar");
      expect(bar, `${sz} title bar exists`).not.toBeNull();
      expect(bar!.h, `${sz} one 44 px title bar`).toBeLessThanOrEqual(44.5);
      // Outcome is open by default; every summary is a 44 px target.
      const st = await p.evaluate(() => ({
        outcomeOpen: (document.querySelector('[data-testid="session-sec-outcome"]') as HTMLDetailsElement | null)?.open ?? null,
        sums: [...document.querySelectorAll<HTMLElement>(".kb-sp__sum")].map((e) => Math.round(e.getBoundingClientRect().height * 10) / 10),
      }));
      expect(st.outcomeOpen, `${sz} Outcome open by default`).toBe(true);
      expect(Math.min(...st.sums), `${sz} section summaries`).toBeGreaterThanOrEqual(43.5);
      // Inline text links inside a section body are prose, not chrome targets.
      // (Content of a closed section is not on screen.)
      const small = await sweepTargets(p, '[data-testid="session-page"]', [".kb-sp__body a", ".kb-sp__sec:not([open]) .kb-sp__body *"]);
      console.log(`PHUI2-PROBE sweep session-page ${sz} ${small.length} boxes under 44: ${small.slice(0, 12).map((x) => `${x.sel} ${x.w}x${x.h}`).join("; ") || "none"}`);
      expect(small, `${sz} targets under 44 px`).toEqual([]);
      expect(await noHorizontalOverflow(p), `${sz} horizontal overflow`).toBeLessThanOrEqual(0);
      assertCaps(rs, "session-page", size);
    },
  });
});

test("sessions probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
