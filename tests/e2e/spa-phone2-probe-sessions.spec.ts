import { expect, test, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { BASE } from "./helpers";
import {
  SIZES,
  answer,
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

// PHUI2 unit 0b - sessions and slates probe (web). Answers Q14 (is the sticky day head hidden by, or
// overlapping, the Spine?). The session pages use a seeded parent + subagent child, the slate pages a
// seeded slate with several post kinds; a part that cannot be seeded gives null rows.
//
// PH2-SES-A: the sessions, session-page and session-sheet surfaces now ENFORCE the caps their rows own in
// `fixtures/phone2-caps.json` (owner SES-A, field `enforced`), plus the 44 px target sweep, no horizontal
// overflow and the Q14 sticky-day-head assertion. The slates cases moved to spa-phone2-probe-slates.spec.ts (SES-B).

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

// GLANCE3: live beats so the sweep, overflow and cap checks cover the Now band's By folder rows: one blocked
// (with a permission reason) and one working session in two folders. Ended again in afterAll.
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

const LIST: Record<string, Region> = {
  spine: { sel: ".kb-head" },
  "sessions page": { sel: '[data-testid="sessions-view"]' },
  head: { sel: ".kb-ses__head--phone" },
  "view bar": { sel: ".kb-ses__viewbar" },
  "count line": { sel: ".kb-ses__countline" },
  "search field": { sel: ".kb-ses__search" },
  "day heads": { sel: ".kb-ses__bucket-head", all: true },
  "session rows": { sel: ".kb-ses__buckets .kb-ses__row", all: true },
  "tab bar": { sel: ".kb-tabbar" },
};

test("sessions: list, Q14 sticky day head against the Spine", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "sessions",
    open: goto("/sessions", '[data-testid="sessions-view"]'),
    regions: LIST,
    after: async (p, size, rs) => {
      const sz = `${size.width}x${size.height}`;
      // Q14: the list scrolls with the PAGE on a phone, so scroll the window and read the day head against the Spine.
      const m = await p.evaluate(() => {
        const head = document.querySelector<HTMLElement>(".kb-ses__bucket-head");
        const spine = document.querySelector<HTMLElement>(".kb-head");
        if (!head || !spine) return null;
        const scrollable = document.documentElement.scrollHeight - window.innerHeight;
        // GLANCE5: the Now band is no longer a bounded scroller, so live rows push the list down; scroll the
        // page's own scroller (window, or the nearest scrolling ancestor) until the day head has stuck 60px
        // under the Spine (never less than the old 180px).
        let sc: HTMLElement | null = head.parentElement;
        while (sc && !(sc.scrollHeight > sc.clientHeight + 1 && /(auto|scroll)/.test(getComputedStyle(sc).overflowY))) {
          sc = sc.parentElement;
        }
        const headDocTop = head.getBoundingClientRect().top + (sc ? sc.scrollTop : window.scrollY);
        const want = Math.max(180, headDocTop - spine.getBoundingClientRect().bottom + 60);
        if (sc) sc.scrollTo(0, Math.min(want, sc.scrollHeight - sc.clientHeight));
        else window.scrollTo(0, Math.min(want, Math.max(0, scrollable)));
        const hb = head.getBoundingClientRect();
        const sb = spine.getBoundingClientRect();
        const hit = document.elementFromPoint(hb.left + hb.width / 2, hb.top + Math.min(8, hb.height / 2));
        return {
          headTop: Math.round(hb.top * 10) / 10,
          headBottom: Math.round(hb.bottom * 10) / 10,
          spineBottom: Math.round(sb.bottom * 10) / 10,
          overlap: Math.round((sb.bottom - hb.top) * 10) / 10,
          scrolled: Math.round(sc ? sc.scrollTop : window.scrollY),
          scrollable,
          topToken: getComputedStyle(head).top,
          hitIsHead: !!hit && (hit === head || head.contains(hit)),
          hitBy: hit ? `${hit.tagName.toLowerCase()}.${[...hit.classList].slice(0, 2).join(".")}` : "none",
        };
      });
      answer(
        14,
        m
          ? `web ${sz} day head top=${m.headTop} bottom=${m.headBottom} sticky top=${m.topToken} | Spine bottom=${m.spineBottom} | overlap=${m.overlap}px | after scrolling the page ${m.scrolled}px (scrollable ${m.scrollable}) the point on the head hits ${m.hitIsHead ? "the head" : m.hitBy}`
          : `web ${sz} null (no day head or no Spine)`,
      );
      if (m) {
        // Q14 assertion: the day head is never under the Spine, and it is the thing hit at its own point.
        expect(m.headTop, `${sz} day head top vs Spine bottom`).toBeGreaterThanOrEqual(m.spineBottom - 0.5);
        expect(m.hitIsHead, `${sz} the day head is not covered (hit ${m.hitBy})`).toBe(true);
      }
      await p.evaluate(() => {
        window.scrollTo(0, 0);
        for (let e: HTMLElement | null = document.querySelector<HTMLElement>('[data-testid="sessions-view"]'); e; e = e.parentElement) if (e.scrollTop) e.scrollTop = 0;
      });
      // One 44 px head, a one-row ViewBar inside it, a count line under it.
      const head = boxOf(rs, "sessions", size, "head");
      expect(head, `${sz} head exists`).not.toBeNull();
      expect(head!.h, `${sz} head is one 44 px row`).toBeLessThanOrEqual(44);
      expect(head!.h).toBeGreaterThanOrEqual(43.5);
      // Every target is at least 44 px.
      const small = await sweepTargets(p, '[data-testid="sessions-view"]');
      console.log(`PHUI2-PROBE sweep sessions ${sz} ${small.length} boxes under 44: ${small.slice(0, 12).map((x) => `${x.sel} ${x.w}x${x.h}`).join("; ") || "none"}`);
      expect(small, `${sz} targets under 44 px`).toEqual([]);
      const over = await noHorizontalOverflow(p);
      console.log(`PHUI2-PROBE overflow sessions ${sz} ${over}`);
      expect(over, `${sz} horizontal overflow`).toBeLessThanOrEqual(0);
      // elementFromPoint at the corners and centre of each row cell / head control hits that control.
      for (const sel of [
        '[data-testid="continue-in-terminal"]',
        '[data-testid="session-subagents-chip"]',
        '[data-testid="sessions-search-toggle"]',
        "[data-kb-viewbar-more]",
        '[data-testid="sessions-project-pill"]',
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

test("sessions: inspector sheet (?focus=)", async ({ page }, info) => {
  const sid = seed?.session?.parent ?? "phone2-no-session";
  await probeSurface(page, info, {
    surface: "session-sheet",
    open: goto(`/sessions?focus=${sid}`, "[data-kb-sheet]"),
    regions: {
      sheet: { sel: "[data-kb-sheet]" },
      scrim: { sel: ".kb-sheet-scrim" },
      "open page link": { sel: '[data-testid="session-open-page"]' },
      "action cells": { sel: ".kb-ses__ins-actions--cells .kb-ses__ins-cell", all: true },
      close: { sel: '[data-testid="session-sheet-close"]' },
    },
    after: async (p, size, rs) => {
      const sz = `${size.width}x${size.height}`;
      if (!seed?.session) return;
      for (const region of ["open page link", "close"]) {
        const b = boxOf(rs, "session-sheet", size, region);
        expect(b, `${sz} ${region} exists`).not.toBeNull();
        expect(b!.h, `${sz} ${region} height`).toBeGreaterThanOrEqual(43.5);
        expect(b!.w, `${sz} ${region} width`).toBeGreaterThanOrEqual(43.5);
      }
      const cells = rs.find((r) => r.surface === "session-sheet" && r.size === sz && r.keyboard === "closed" && r.region === "action cells");
      for (const c of cells?.boxes ?? []) {
        expect(c.h).toBeGreaterThanOrEqual(43.5);
        expect(c.w).toBeGreaterThanOrEqual(43.5);
      }
      const sweep = await sweepTargets(p, ".kb-ses__ins-head--sheet, .kb-ses__ins-actions--cells");
      expect(sweep, `${sz} sheet head and action targets under 44 px`).toEqual([]);
      assertCaps(rs, "session-sheet", size);
    },
  });
});

test("sessions probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
