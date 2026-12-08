import { test, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { SIZES, answer, attachAggregate, noHorizontalOverflow, probeSurface, sweepTargets, type Region } from "./fixtures/phone2-probe";
import { cleanupPhone2, seedPhone2, type Phone2Seed } from "./fixtures/phone2-fixtures";

// PHUI2 unit 0b - sessions and slates probe (web). Answers Q14 (is the sticky day head hidden by, or
// overlapping, the Spine?). The session pages use a seeded parent + subagent child, the slate pages a
// seeded slate with several post kinds; a part that cannot be seeded gives null rows. Measurement only.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });
test.setTimeout(240_000); // many sizes x states per test; a slow seed must not cut a probe short

let seed: Phone2Seed | null = null;
test.beforeAll(async ({ playwright }) => {
  test.setTimeout(120_000);
  const request = await playwright.request.newContext();
  seed = await seedPhone2(request).catch(() => null);
  console.log(`PHUI2-PROBE seed sessions: session=${seed?.session ? "ok" : "null"} slate=${seed?.slate ? seed.slate.kinds.join("+") : "null"} missing=${seed?.missing.join(",") || "none"}`);
  await request.dispose();
});
test.afterAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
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
  header: { sel: ".kb-ses__head" },
  "view bar": { sel: ".kb-ses__viewbar" },
  "search field": { sel: ".kb-ses__search" },
  "presence strip": { sel: ".kb-ses__presence-strip" },
  "day heads": { sel: ".kb-ses__bucket-head", all: true },
  "session rows": { sel: ".kb-ses__buckets [data-session-id], .kb-ses__buckets li, .kb-ses__row", all: true },
  "tab bar": { sel: ".kb-tabbar" },
};

test("sessions: list, Q14 sticky day head against the Spine", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "sessions",
    open: goto("/sessions", '[data-testid="sessions-view"]'),
    regions: LIST,
    after: async (p, size) => {
      const sz = `${size.width}x${size.height}`;
      const m = await p.evaluate(() => {
        const sc = document.querySelector<HTMLElement>(".kb-ses__buckets");
        const head = document.querySelector<HTMLElement>(".kb-ses__bucket-head");
        const spine = document.querySelector<HTMLElement>(".kb-head");
        if (!head || !spine) return null;
        const scrollable = sc ? sc.scrollHeight - sc.clientHeight : 0;
        if (sc) sc.scrollTop = Math.min(180, Math.max(0, scrollable));
        const hb = head.getBoundingClientRect();
        const sb = spine.getBoundingClientRect();
        const hit = document.elementFromPoint(hb.left + hb.width / 2, hb.top + Math.min(8, hb.height / 2));
        return {
          headTop: Math.round(hb.top * 10) / 10,
          headBottom: Math.round(hb.bottom * 10) / 10,
          spineBottom: Math.round(sb.bottom * 10) / 10,
          overlap: Math.round((sb.bottom - hb.top) * 10) / 10,
          scrolled: sc ? Math.round(sc.scrollTop) : 0,
          scrollable,
          hitIsHead: !!hit && (hit === head || head.contains(hit)),
          hitBy: hit ? `${hit.tagName.toLowerCase()}.${[...hit.classList].slice(0, 2).join(".")}` : "none",
        };
      });
      answer(
        14,
        m
          ? `web ${sz} day head top=${m.headTop} bottom=${m.headBottom} | Spine bottom=${m.spineBottom} | overlap=${m.overlap}px | after scrolling the list ${m.scrolled}px (scrollable ${m.scrollable}) the point on the head hits ${m.hitIsHead ? "the head" : m.hitBy}`
          : `web ${sz} null (no day head or no Spine)`,
      );
      const small = await sweepTargets(p, '[data-testid="sessions-view"]');
      console.log(`PHUI2-PROBE sweep sessions ${sz} ${small.length} boxes under 44: ${small.slice(0, 12).map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
      console.log(`PHUI2-PROBE overflow sessions ${sz} ${await noHorizontalOverflow(p)}`);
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
      sections: { sel: '[data-testid^="session-sec-"]', all: true },
      "open sections": { sel: '[data-testid^="session-sec-"][open]', all: true },
    },
  });
});

test("sessions: inspector sheet (?focus=)", async ({ page }, info) => {
  const sid = seed?.session?.parent ?? "phone2-no-session";
  await probeSurface(page, info, {
    surface: "session-sheet",
    open: goto(`/sessions?focus=${sid}`, ".kb-ses__inspector, .kb-ses__inspector--sheet"),
    regions: {
      sheet: { sel: ".kb-ses__inspector--sheet, .kb-ses__inspector" },
      scrim: { sel: ".kb-pinsp-scrim" },
      "open page link": { sel: '[data-testid="session-open-page"]' },
    },
  });
});

test("slates: list and board", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "slates",
    open: goto("/slates", ".slates-view"),
    regions: { spine: { sel: ".kb-head" }, page: { sel: ".slates-view" }, rows: { sel: '[data-testid^="slate-row-"]', all: true } },
  });
  const slug = seed?.slate?.slug ?? "phone2-no-slate";
  await probeSurface(page, info, {
    surface: "slate-board",
    open: goto(`/slates/${slug}`, ".slate-board__cols"),
    regions: {
      spine: { sel: ".kb-head" },
      "now band": { sel: '[role="status"]' },
      columns: { sel: ".slate-board__cols", all: true },
      lanes: { sel: ".slate-lane", all: true },
      cards: { sel: ".slate-card, .slate-board__cols li, .slate-board__cols article", all: true },
    },
  });
});

test("sessions probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
