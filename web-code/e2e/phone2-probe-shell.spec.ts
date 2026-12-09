import { expect, test, type Page } from "@playwright/test";
import { BASE, REPO_NAME } from "./helpers";
import { SIZES, answer, attachAggregate, cornerSamples, cornerSummary, noHorizontalOverflow, probeSurface, sweepTargets, type Region } from "./phone2-probe";

// PHUI2 unit 0b - shell probe (kb-code): the Spine, the pages (Home, Inbox, Collections, Settings,
// Workspaces), the NavSheet and the Omnibox with the keyboard (480/440). Answers Q1 (does the Spine
// overflow at 360 with a 40-char repo name and a 30-char ref?) and Q12 (which shell renders at 915x412
// touch). Measurement only. The cascade proof of the phone stylesheets lives in the kb SPA probe; this
// app has its own stubs and the check here is that each stub reaches :root at 390.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

const SPINE: Record<string, Region> = {
  topbar: { sel: ".kbc-topbar", must: true },
  "topbar children": { sel: ".kbc-topbar > *", all: true },
  "spine menu": { sel: "[data-kb-spine-menu], .kbc-topbar .kb-spine__menu" },
  "repo pill": { sel: ".kbc-repopill" },
  "ref chip": { sel: "[data-kbc-ref-chip], .kbc-topbar__ref" },
  search: { sel: ".kbc-topbar__search" },
  "icon buttons": { sel: ".kbc-topbar .kbc-iconbtn", all: true },
};

const goto = (path: string, ready = ".kbc-topbar") => async (page: Page): Promise<void> => {
  await page.goto(`${BASE}${path}`);
  await page.locator(ready).first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
};

const PAGES: [string, string, string][] = [
  ["home", "/", ".kbc-home-card__name"],
  ["inbox", "/~inbox", ".kbc-topbar"],
  ["collections", `/r/${REPO_NAME}/~collections`, ".kbc-topbar"],
  ["settings", "/~settings", ".kbc-topbar"],
  ["workspaces", `/r/${REPO_NAME}/~workspaces`, ".kbc-topbar"],
];

for (const [name, path, ready] of PAGES) {
  test(`shell: ${name}`, async ({ page }, info) => {
    await probeSurface(page, info, {
      surface: `c-${name}`,
      open: goto(path, ready),
      regions: { ...SPINE, "page header": { sel: ".kbc-pageheader, [data-kbc-pageheader]" }, "meta line": { sel: ".kbc-metaline, [data-kbc-metaline]" }, main: { sel: "#main, main" } },
      after: async (p, size) => {
        const sz = `${size.width}x${size.height}`;
        const small = await sweepTargets(p, "body", [".kbc-codeview *"]);
        console.log(`PHUI2-PROBE sweep c-${name} ${sz} ${small.length} boxes under 44: ${small.slice(0, 12).map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
        console.log(`PHUI2-PROBE overflow c-${name} ${sz} ${await noHorizontalOverflow(p)}`);
      },
    });
  });
}

test("shell: NavSheet", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "c-nav-sheet",
    open: async (p) => {
      await goto(`/r/${REPO_NAME}`)(p);
      await p.locator("[data-kb-spine-menu], .kbc-topbar .kb-spine__menu").first().click().catch(() => undefined);
      await p.waitForTimeout(400);
    },
    regions: { dialog: { sel: '[role="dialog"]' }, links: { sel: '[role="dialog"] a', all: true }, ...SPINE },
  });
});

test("shell: Omnibox with the keyboard", async ({ page }, info) => {
  await probeSurface(page, info, {
    surface: "c-omnibox",
    open: async (p) => {
      await goto(`/r/${REPO_NAME}`)(p);
      await p.locator(".kbc-topbar__search").first().click().catch(() => undefined);
      await p.locator(".kbc-omnibox").waitFor({ state: "visible", timeout: 10_000 }).catch(() => undefined);
    },
    regions: {
      dialog: { sel: ".kbc-omnibox" },
      head: { sel: ".kbc-omnibox__head" },
      input: { sel: ".kbc-omnibox__input" },
      body: { sel: ".kbc-omnibox__body" },
      rows: { sel: ".kbc-omnibox__body [role=option]", all: true },
    },
    keyboard: true,
    beforeKeyboard: async (p) => {
      await p.locator(".kbc-omnibox__input").first().focus().catch(() => undefined);
    },
  });
});

// Q1: the Spine at 360 with a 40-char repo name and a 30-char ref. There is no such repo in the fixture,
// so the two labels are rewritten in place (text only) and the layout read back: what width is left for
// the search field and the menu, and does the bar scroll or clip?
test("Q1: Spine at 360 with a 40-char repo name and a 30-char ref", async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 640 });
  // The ref chip only renders on a reader FILE route that carries a ref.
  await goto(`/r/${REPO_NAME}/lib.rs?ref=main`, "[data-kbc-ref-chip]")(page);
  const m = await page.evaluate(() => {
    const repo = document.querySelector<HTMLElement>(".kbc-repopill-name");
    const ref = document.querySelector<HTMLElement>("[data-kbc-ref-chip]");
    if (repo) repo.textContent = "r".repeat(40);
    if (ref) {
      ref.textContent = "@" + "b".repeat(30);
    }
    const bar = document.querySelector<HTMLElement>(".kbc-topbar");
    const w = (sel: string) => {
      const e = document.querySelector<HTMLElement>(sel);
      if (!e) return null;
      const r = e.getBoundingClientRect();
      return { w: Math.round(r.width), h: Math.round(r.height), right: Math.round(r.right) };
    };
    return {
      bar: bar ? { clientW: bar.clientWidth, scrollW: bar.scrollWidth } : null,
      repo: w(".kbc-repopill"),
      ref: w("[data-kbc-ref-chip]"),
      search: w(".kbc-topbar__search"),
      menu: w("[data-kb-spine-menu], .kbc-topbar .kb-spine__menu"),
      page: document.documentElement.scrollWidth - window.innerWidth,
    };
  });
  answer(
    1,
    m.bar
      ? `kb-code 360x640 bar clientWidth ${m.bar.clientW} scrollWidth ${m.bar.scrollW} (overflow ${m.bar.scrollW - m.bar.clientW}px, page ${m.page}px) | repo pill ${JSON.stringify(m.repo)} | ref chip ${JSON.stringify(m.ref)} | search left ${m.search ? m.search.w : null}px | menu ${m.menu ? m.menu.w : null}px`
      : "kb-code 360x640 null (no top bar)",
  );
});

// Q12: which shell renders on a landscape phone (915x412, touch)?
test("Q12: 915x412 touch pass: which shell renders", async ({ page }) => {
  await page.setViewportSize({ width: 915, height: 412 });
  await goto(`/r/${REPO_NAME}/lib.rs`)(page);
  const m = await page.evaluate(() => {
    const vis = (sel: string) => {
      const e = document.querySelector(sel);
      if (!e) return null;
      const r = e.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== "hidden";
    };
    return { doors: vis(".kbc-topbar__doors"), burger: vis("[data-kbc-burger]"), inspectorToggle: vis("[data-kbc-inspector-toggle]"), outline: vis(".kbc-reader__outline"), coarse: window.matchMedia("(pointer: coarse)").matches };
  });
  const shell = m.burger || m.inspectorToggle ? "phone" : "desktop";
  answer(12, `kb-code 915x412 touch -> ${shell} shell (doors ${m.doors}, burger ${m.burger}, inspector toggle ${m.inspectorToggle}, outline rail ${m.outline}, coarse ${m.coarse})`);
});

test("every phone stub stylesheet reaches :root at 390", async ({ page }) => {
  await goto("/")(page);
  const names = ["shell", "reader", "reader-tree", "find", "review-room", "review-diff"];
  const got = await page.evaluate((ns) => ns.map((n) => [n, getComputedStyle(document.documentElement).getPropertyValue(`--phone2-${n}`).trim()] as const), names);
  expect(got.filter(([, v]) => v !== "1").map(([n]) => n)).toEqual([]);
});

test("kb-code shell probe aggregate", async ({}, info) => {
  await attachAggregate(info);
});
