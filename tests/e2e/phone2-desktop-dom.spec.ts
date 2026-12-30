import { test, expect, type Page, type Request } from "./test";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { BASE } from "./helpers";
import { ARTIFACT } from "./fixtures/phone2-fixtures";

// PHUI2 unit 0b - the desktop-DOM snapshot (kb SPA). A phone change must not move one desktop element;
// a deliberate desktop redesign must say which routes it moved. Each test loads ONE route at 1280x800
// (fine pointer, no touch), reduces the page to its STRUCTURE, and compares a hash with the committed
// file `__snapshots__/phone2-desktop-dom/<slug>.sha256` (one line: sha256 hex, two spaces, the normalised
// byte length). One file per route, so two units rarely touch the same one.
//
// WHAT IS HASHED. Element names, `class`, `role`, `id` (React useId values `:r..:` and `_r_.._` removed), the NAMES of
// `aria-*` and `data-*` attributes, and the VALUES of `data-testid` and `data-kb-act` (the stable hooks).
// Dropped: text nodes, `style`, `src`/`href`/`srcset`, every other attribute value, scripts, styles,
// links, meta, templates, svg and canvas contents, and anything inside an iframe (its body is never read).
// A run of identical sibling subtrees collapses to one (a list of 12 cards and a list of 40 hash alike),
// so the hash does not depend on how much data earlier specs left in the corpus.
// Also dropped: the reading-progress bar, read-by line and folder reading chip of the inspector (they follow what
// earlier specs opened), the token `is-stop`, the contents of `.history__list`, `.activity-calendar__cells` and `.cfg__form` (data lists in the
// history and config views, whose rows and order follow the corpus and config earlier specs left), the whole `.live__tail` of Settings > Live (kept as an empty element: it shows a hint until the first SSE frame of any daemon event lands and a table after it, so hint-vs-table follows timing, not structure; the chrome and the tail element itself stay hashed). And, because they follow scroll or reading state, not the page's structure: the class tokens
// `is-on` and `kb-toc-spy__item--skim`/`--read` (whether an earlier load of the route already recorded reading progress is the INFERRED cause of `reader-versions` moving by 23 bytes between two loads; inferred, not observed: the cause was not reproduced). Browser storage is cleared before every load, and the read waits
// until two reads 400 ms of page time apart agree (see `elapse`). Every run prints the normalised markup as `PHUI2-DOM-NORM-LINE`
// lines, so two runs can be diffed from their logs to see WHY a hash moved.
// Each route loads twice in one test and the two hashes must agree before the compare, which catches a
// nondeterministic render. A mismatch fails and attaches the normalised markup (`<slug>.normalised.txt`).
//
// HOW TO REFRESH ONE ROUTE (a desktop unit that changed it on purpose, in one small commit):
//   1. Dispatch the ci.yml workflow on your branch with update_snapshots=true (it runs this spec with
//      --update-snapshots=all, which is the ONLY mode that writes these files; a normal run, and
//      Playwright's default "missing" mode, only compares and fails on a missing file).
//   2. Download the `e2e-snapshots` artifact (it holds the whole `tests/e2e/__snapshots__` tree).
//   3. Copy ONLY the `phone2-desktop-dom/<slug>.sha256` files of the routes your unit legitimately
//      changed. Do not copy PNGs or other routes' hashes; an unchanged file is byte-identical anyway.
//   4. Commit by path as `test: refresh desktop-dom snapshot (<UNIT>)` and put the reason per route in
//      the PR body. After a `git merge --signoff` conflict in one of these files, re-run steps 1-3,
//      never hand-edit a hash.
// A new route is a new test title plus its new `.sha256` file, added the same way.

test.use({ viewport: { width: 1280, height: 800 } });

// Every load starts from empty browser storage: the SPA remembers the last kb (and other view state), so
// without this the second load of an unscoped route renders a different scope pill than the first.
// The page clock is pinned to the instant the fixtures were written (global-setup): the canvas route
// draws a 90-day grid ending TODAY (UTC), and the run that straddled 00:00 UTC (48898686112) rendered
// a trailing empty day on one load and not the other, then differed from the committed hash on the
// retry. The pinned day is the day the data was made on, i.e. the render the snapshot recorded.
test.beforeEach(async ({ page }) => {
  const setupMs = Number(process.env.KB_E2E_SETUP_MS);
  // Either call puts the page's timers on the page clock, which `elapse` runs forward.
  if (Number.isFinite(setupMs) && setupMs > 0) await page.clock.setFixedTime(setupMs);
  else await page.clock.install();
  await page.addInitScript(() => {
    try {
      localStorage.clear();
      sessionStorage.clear();
    } catch {
      /* storage unavailable */
    }
  });
});

const DIR = join(__dirname, "__snapshots__", "phone2-desktop-dom");

type Route = { slug: string; path: string; ready: string; act?: (page: Page) => Promise<void>; settle?: (page: Page) => Promise<void> };

// DOMFLAKE2: the Versions panel reaches its terminal state in steps (timeline fetch, then the effect that
// picks `from`, then the diff fetch). Wait for each by the element it produces, never a sleep.
async function settleVersions(page: Page): Promise<void> {
  const panel = page.locator(".versions-panel");
  await expect(panel.locator(".vp__timeline li")).not.toHaveCount(0, { timeout: 15_000 });
  await expect(panel.locator(".vp__timeline .vp__hint", { hasText: /^loading/ })).toHaveCount(0, { timeout: 15_000 });
  // A selectable (non-working) version means the panel picks `from` and fetches a diff.
  if ((await panel.locator(".vp__verbtn:not([disabled])").count()) > 0) {
    await expect(panel.locator(".vp__diffhead")).toBeVisible({ timeout: 15_000 });
  }
  await expect(panel.locator(".vp__diff .vp__hint", { hasText: /^diffing/ })).toHaveCount(0, { timeout: 15_000 });
}

// Two settings tabs draw numbers that only the daemon's 1 Hz `metrics.tick` carries: wait for the first tick.
const TICK_SETTLE: Record<string, (page: Page) => Promise<void>> = {
  overview: async (page) => {
    await expect(page.locator(".dash__kpi", { hasText: "storage queue" }).locator(".dash__kpi-val")).not.toHaveText("—", { timeout: 15_000 });
  },
  traffic: async (page) => {
    await page.locator('section[aria-label="per-route latency"] .dash__table').waitFor({ state: "visible", timeout: 15_000 });
  },
};

const SETTINGS_TABS = ["overview", "live", "slo", "errors", "quarantine", "excluded", "shares", "config", "users", "admin", "pipeline", "traffic", "preferences", "census"];

const ROUTES: Route[] = [
  { slug: "home-grid", path: "/?kb=canon&view=grid", ready: ".kb-card" },
  { slug: "home-list", path: "/?kb=canon&view=list", ready: ".list-row" },
  { slug: "home-press", path: "/?kb=canon&view=press", ready: ".kb-head" },
  { slug: "home-projects", path: "/?kb=canon&view=projects", ready: ".kb-head" },
  { slug: "search", path: "/search?kb=canon&caps=code", ready: ".kb-search-card" },
  { slug: "reader", path: ARTIFACT, ready: ".kb-ctxbar" },
  {
    slug: "reader-comments",
    path: ARTIFACT,
    ready: ".kb-ctxbar",
    act: async (p) => {
      await p.locator('[data-kb-act="dock-comments"]').click();
      await p.locator(".comments-panel").waitFor({ state: "visible" });
    },
  },
  {
    slug: "reader-versions",
    path: ARTIFACT,
    ready: ".kb-ctxbar",
    act: async (p) => {
      await p.locator('[data-kb-act="dock-versions"]').click();
      await p.locator(".versions-panel").waitFor({ state: "visible" });
    },
    settle: settleVersions,
  },
  { slug: "sessions", path: "/sessions", ready: '[data-testid="worklog-view"]' },
  { slug: "slates", path: "/slates", ready: ".slates-view" },
  { slug: "notes", path: "/notes", ready: '[data-testid="notes-view"]' },
  { slug: "lists", path: "/lists", ready: '[data-testid="lists-view"]' },
  { slug: "inbox", path: "/inbox", ready: ".inbox-view" },
  { slug: "memory", path: "/memory", ready: '[data-testid="memory-view"]' },
  { slug: "ambient", path: "/ambient", ready: '[data-testid="ambient-view"]' },
  { slug: "anchors", path: "/anchors", ready: ".kb-head" },
  { slug: "terminals", path: "/terminals", ready: ".kb-head" },
  { slug: "atlas", path: "/?kb=canon&view=atlas", ready: ".atlas__canvas" },
  { slug: "history", path: "/?kb=canon&view=history", ready: ".kb-head" },
  { slug: "canvas", path: "/?kb=canon&view=canvas", ready: ".kb-head" },
  {
    slug: "cmdk",
    // Not the Library: it has a search field of its own and no launcher in the bar.
    path: "/notes",
    ready: ".kb-head",
    act: async (p) => {
      await p.getByRole("button", { name: /open search/i }).first().click();
      await p.getByRole("dialog", { name: "search" }).waitFor({ state: "visible" });
    },
  },
  {
    slug: "capture-sheet",
    path: "/?kb=canon",
    ready: ".kb-head",
    act: async (p) => {
      await p.locator('[data-kb-act="capture"]').click();
      await p.getByRole("dialog", { name: "capture files" }).waitFor({ state: "visible" });
    },
  },
  ...SETTINGS_TABS.map((id) => ({ slug: `settings-${id}`, path: `/settings?tab=${id}#${id}`, ready: '[role="tabpanel"]', settle: TICK_SETTLE[id] })),
];

/** The structure-only serialisation described above. Runs in the page. */
async function normalised(page: Page): Promise<string> {
  return page.evaluate(() => {
    const SKIP = new Set(["script", "style", "link", "meta", "noscript", "template", "title", "head"]);
    const OPAQUE = new Set(["svg", "canvas", "iframe", "math"]);
    const KEEP_VALUE = new Set(["class", "role", "id", "data-testid", "data-kb-act"]);
    const clean = (name: string, v: string): string =>
      name === "id" ? v.replace(/:r[0-9a-z]+:|_r_[0-9a-z]+_/gi, ":r:") : name === "class" ? v.split(/\s+/).filter((t) => t && t !== "is-on" && t !== "is-stop" && !/^kb-toc-spy__item--(skim|unseen|seen|read)$/.test(t)).join(" ") : v;
    // The Live tab's event rows follow whatever the daemon logged lately: leave them out.
    // Data lists whose rows and order follow what earlier specs left behind: kept as an empty element.
    // `.live__tail` swaps an empty hint for a table shell on the first SSE frame, so it is volatile too.
    const VOLATILE = [".history__list", ".activity-calendar__cells", ".cfg__form", ".live__tail"];
    const skipEl = (e: Element) => SKIP.has(e.tagName.toLowerCase()) || (e.tagName === "TR" && e.querySelector(":scope > .live__time") !== null) ||
      e.matches("[data-testid=\"rail-reading\"], .kb-pinsp__folder-chip") ||
      // BPH-A1: index.html's static crash card (hidden unless the app died) is boot chrome, not a view.
      e.id === "kb-crash" ||
      // BPH-B2: Settings' browser-errors line shows whatever earlier specs left in the daemon's ring
      // (a <div> when empty, a <details> list otherwise), so its very tag is volatile: leave it out.
      e.matches('[data-testid="client-errors"]');
    const walk = (el: Element): string => {
      const tag = el.tagName.toLowerCase();
      const attrs: string[] = [];
      for (const a of [...el.attributes].sort((x, y) => (x.name < y.name ? -1 : 1))) {
        // Which section is on screen follows the reading place, like `is-on` above.
        if (a.name === "aria-current" && el.matches(".kb-toc-spy__item")) continue;
        if (KEEP_VALUE.has(a.name)) attrs.push(`${a.name}="${clean(a.name, a.value)}"`);
        else if (a.name.startsWith("aria-") || a.name.startsWith("data-")) attrs.push(a.name);
      }
      const open = `<${tag}${attrs.length ? " " + attrs.join(" ") : ""}>`;
      if (OPAQUE.has(tag) || VOLATILE.some((q) => el.matches(q))) return `${open}</${tag}>`;
      const kids: string[] = [];
      for (const c of el.children) {
        if (skipEl(c)) continue;
        const s = walk(c);
        if (kids.length === 0 || kids[kids.length - 1] !== s) kids.push(s);
      }
      return `${open}${kids.join("")}</${tag}>`;
    };
    return walk(document.body);
  });
}

/** `pending` holds each open request with the time it started. */
type Net = { slug: string; pending: Map<Request, number>; started: number };

/** Routes whose open requests are already in the log. */
const reported = new Set<string>();

/**
 * The page's requests in flight. An event stream never ends, and the page may never read the body of a write or
 * of an error, which can keep the request open: those leave the set when their headers are in. The SharedWorker's
 * script is left out: Chromium announces it on the page but reports its end only to the worker, which Playwright
 * does not follow. `load` waits for that worker's stream instead.
 */
function trackRequests(page: Page, slug: string): Net {
  const net: Net = { slug, pending: new Map(), started: 0 };
  const done = (r: Request): void => void net.pending.delete(r);
  page.on("request", (r) => {
    if (/\/sse\.worker[-.][^/]*$/.test(new URL(r.url()).pathname)) return;
    net.pending.set(r, Date.now());
    net.started += 1;
  });
  page.on("requestfinished", done);
  page.on("requestfailed", done);
  page.on("response", (res) => {
    const stream = (res.headers()["content-type"] ?? "").includes("text/event-stream");
    if (stream || !res.ok() || res.request().method() !== "GET") done(res.request());
  });
  return net;
}

/**
 * Two rendered frames. The page clock owns requestAnimationFrame, so frames are counted by ResizeObserver, whose
 * first callback runs while the next frame is laid out.
 */
async function drawn(page: Page): Promise<void> {
  await page.evaluate(async () => {
    for (let i = 0; i < 2; i++) {
      await new Promise<void>((done) => {
        const ro = new ResizeObserver(() => {
          ro.disconnect();
          done();
        });
        ro.observe(document.documentElement);
      });
    }
  });
}

/**
 * No request in flight, and none started while the answers were drawn; gives up at `deadline`. The first time a
 * route gives up, the log names what is still open, because such a request makes every wait take its full time.
 */
async function quiet(page: Page, net: Net, deadline: number): Promise<void> {
  let seen: number;
  do {
    seen = net.started;
    while (net.pending.size > 0 && Date.now() < deadline) await new Promise((r) => setTimeout(r, 10));
    await drawn(page);
  } while ((net.pending.size > 0 || net.started !== seen) && Date.now() < deadline);
  if (net.pending.size === 0 || reported.has(net.slug)) return;
  reported.add(net.slug);
  for (const [r, at] of net.pending) {
    console.log(`PHUI2-DOM-PENDING ${net.slug} ${r.method()} ${new URL(r.url()).pathname} ${Date.now() - at}`);
  }
}

/**
 * Let `ms` pass for the page: wait for its requests (never longer than `ms`), then run every page timer due in the
 * rest of that time, then wait for what those timers requested. A timer chain or a slow answer gets the same `ms`
 * as in a real wait; only the idle time is skipped.
 */
async function elapse(page: Page, net: Net, ms: number): Promise<void> {
  const deadline = Date.now() + ms;
  await quiet(page, net, deadline);
  const left = deadline - Date.now();
  if (left > 0) await page.clock.runFor(left);
  await quiet(page, net, deadline);
}

async function load(page: Page, r: Route): Promise<string> {
  const net = trackRequests(page, r.slug);
  await page.goto(`${BASE}${r.path}`);
  await page.locator(r.ready).first().waitFor({ state: "visible", timeout: 20_000 });
  if (r.act) await r.act(page);
  if (r.settle) await r.settle(page);
  // The event stream runs in a SharedWorker, outside this page's requests, and its connect triggers reads.
  await page.waitForFunction(
    () => {
      const w = window as unknown as { __KB_SSE__?: { status(): { daemons: { phase: string }[] } } };
      const daemons = w.__KB_SSE__?.status().daemons ?? [];
      return daemons.length > 0 && daemons.every((d) => d.phase !== "disconnected");
    },
    undefined,
    { timeout: 15_000 },
  );
  // Settle: late async decorations (gutters, highlight spans, counts) must not leak into the hash, so let
  // 1200 ms pass for the page, then wait until two reads 400 ms of page time apart agree (bounded; a render
  // that never settles fails the two-load check).
  for (let i = 0; i < 3; i++) await elapse(page, net, 400);
  let prev = await normalised(page);
  for (let i = 0; i < 12; i++) {
    await elapse(page, net, 400);
    const cur = await normalised(page);
    if (cur === prev) return cur;
    prev = cur;
  }
  return prev;
}

for (const r of ROUTES) {
  test(`dom ${r.slug}`, async ({ page }, info) => {
    const a = await load(page, r);
    const b = await load(page, r);
    const sha = (s: string) => createHash("sha256").update(s).digest("hex");
    if (a !== b) await info.attach(`${r.slug}.first.txt`, { body: a, contentType: "text/plain" });
    if (a !== b) await info.attach(`${r.slug}.second.txt`, { body: b, contentType: "text/plain" });
    if (a !== b) {
      // Say WHERE the two loads differ, in the log: the first differing tag and a little context.
      const ta = a.split(/(?=<)/);
      const tb = b.split(/(?=<)/);
      let i = 0;
      while (i < ta.length && ta[i] === tb[i]) i++;
      console.log(`PHUI2-DOM-DIFF ${r.slug} at tag ${i}: first=${JSON.stringify(ta.slice(Math.max(0, i - 2), i + 3).join("")).slice(0, 400)} second=${JSON.stringify(tb.slice(Math.max(0, i - 2), i + 3).join("")).slice(0, 400)}`);
    }
    expect(sha(a), `${r.slug}: two loads of the same route disagree (a nondeterministic render)`).toBe(sha(b));

    const line = `${sha(a)}  ${Buffer.byteLength(a)}\n`;
    // The full normalised markup, once per route, so a later run's log can be diffed against this one.
    console.log(`PHUI2-DOM-NORM ${r.slug} ${a.replace(/></g, ">\n<")}`.replace(/\n/g, "\nPHUI2-DOM-NORM-LINE "));
    const file = join(DIR, `${r.slug}.sha256`);
    if (info.config.updateSnapshots === "all") {
      mkdirSync(DIR, { recursive: true });
      // Rewrite only on a real change, so an unchanged route stays byte-identical.
      if (!existsSync(file) || readFileSync(file, "utf8") !== line) writeFileSync(file, line);
      return;
    }
    expect(existsSync(file), `${r.slug}: no committed hash (dispatch ci.yml with update_snapshots=true; see the top of this spec)`).toBe(true);
    const want = readFileSync(file, "utf8");
    if (want !== line) await info.attach(`${r.slug}.normalised.txt`, { body: a, contentType: "text/plain" });
    expect(line, `${r.slug}: the desktop DOM changed (hash,length)`).toBe(want);
  });
}

// DOMFLAKE: the Live tail flips from a hint to a table when the first SSE frame lands. A real frame
// arriving AFTER the settled read must not change the normalised markup. The emitter is the real
// source pause/resume route (`source.paused` / `source.resumed` frames, state restored in `finally`).
test("dom settings-live is stable when an SSE frame lands mid-load", async ({ page, request }) => {
  const live = ROUTES.find((r) => r.slug === "settings-live")!;
  const before = await load(page, live);
  const sources = (await (await request.get(`${BASE}/api/kb/canon/sources`)).json()) as Array<{ slug: string; paused: boolean }>;
  expect(sources.length, "the canon kb has a source to pause").toBeGreaterThan(0);
  const src = sources[0].slug;
  try {
    expect((await request.post(`${BASE}/api/kb/canon/sources/${src}/pause`)).ok()).toBe(true);
    await page.locator(".live__tail table.live__table").waitFor({ state: "visible", timeout: 10_000 });
  } finally {
    await request.post(`${BASE}/api/kb/canon/sources/${src}/resume`);
  }
  await expect.poll(() => normalised(page), { message: "the desktop DOM changed after a frame landed" }).toBe(before);
});

// DOMFLAKE2: a diff that lands late (here held for 3 s, well past the 1600 ms load() gives slow requests)
// must not change what a load reports: load() waits for the panel's terminal state.
test("dom reader-versions is stable when the diff lands late", async ({ page }) => {
  const route = ROUTES.find((r) => r.slug === "reader-versions")!;
  const settled = await load(page, route);
  await page.route("**/api/kb/*/artifacts/*/diff*", async (rt) => {
    await new Promise((res) => setTimeout(res, 3000));
    await rt.continue().catch(() => undefined);
  });
  const late = await load(page, route);
  await page.unroute("**/api/kb/*/artifacts/*/diff*");
  expect(late, "a late diff changed the normalised Versions panel").toBe(settled);
});
