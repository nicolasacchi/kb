import { test, expect, type Page } from "@playwright/test";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { BASE, REPO_DIR, REPO_NAME } from "./helpers";
import { FEATURE_BRANCH, FEATURE_FILE, KNOWN_FILE } from "./fixture-repo";
import { createReview } from "./phone2-probe";

// PHUI2 unit 0b - the desktop-DOM snapshot (kb-code SPA). A phone change must not move one desktop
// element; a deliberate desktop redesign must say which routes it moved. Each test loads ONE route at
// 1280x800 (fine pointer, no touch), reduces the page to its STRUCTURE, and compares a hash with the
// committed file `__snapshots__/phone2-desktop-dom/<slug>.sha256` (one line: sha256 hex, two spaces, the
// normalised byte length). One file per route, so two units rarely touch the same one.
//
// WHAT IS HASHED. Element names, `class`, `role`, `id` (React useId values `:r..:` removed), the NAMES of
// `aria-*` and `data-*` attributes, and the VALUES of `data-testid` and `data-kb-act`. Dropped: text
// nodes, `style`, `src`/`href`/`srcset`, every other attribute value, scripts, styles, links, meta,
// templates, svg and canvas contents, anything inside an iframe, the focus class token `is-focused` and
// CodeMirror's `cm-focused` (where focus lands is timing) and its generated style-mod class names (`\u037c`
// plus base-36, e.g. `\u037c1`: they follow the extension set and mount order, not the page structure), the lazily arriving breadcrumb symbol trail, the `is-on` token of the pane selector in the inspector (it follows which editor holds focus, which is timing), the line-gutter dots (the active line grows one when the editor takes focus), the annotation threads of the reader rail (what earlier specs
// created), and the children of the entity
// card's co-change partner list (`.kbc-entity__partners`) and of the branch rows (`.kbc-bviews__rows`, whose
// chips follow the reviews earlier specs created). Every run prints the normalised markup as
// `PHUI2-DOM-NORM-LINE` lines, so two runs can be diffed from their logs. A run of identical sibling subtrees
// collapses to one, so the hash does not depend on how much data earlier specs left behind.
// Each route loads twice in one test and the two hashes must agree before the compare, which catches a
// nondeterministic render. A mismatch fails and attaches the normalised markup (`<slug>.normalised.txt`).
//
// HOW TO REFRESH ONE ROUTE (a desktop unit that changed it on purpose, in one small commit):
//   1. Dispatch the ci.yml workflow on your branch with update_snapshots=true (it runs this spec with
//      --update-snapshots=all, which is the ONLY mode that writes these files; a normal run, and
//      Playwright's default "missing" mode, only compares and fails on a missing file).
//   2. Download the `code-e2e-snapshots` artifact (it holds `web-code/e2e/__snapshots__`).
//   3. Copy ONLY the `phone2-desktop-dom/<slug>.sha256` files of the routes your unit legitimately
//      changed. Do not copy the ARIA goldens or other routes' hashes.
//   4. Commit by path as `test: refresh desktop-dom snapshot (<UNIT>)` and put the reason per route in
//      the PR body. After a `git merge --signoff` conflict in one of these files, re-run steps 1-3,
//      never hand-edit a hash.
// A new route is a new test title plus its new `.sha256` file, added the same way.

test.use({ viewport: { width: 1280, height: 800 } });

const DIR = join(__dirname, "__snapshots__", "phone2-desktop-dom");

type Route = { slug: string; path: (reviewId: number | null) => string | null; ready: string; act?: (page: Page) => Promise<void> };

const PANE2 = encodeURIComponent(`${FEATURE_FILE}@${FEATURE_BRANCH}:`);

const ROUTES: Route[] = [
  { slug: "home", path: () => "/", ready: ".kbc-topbar" },
  { slug: "search", path: () => "/search?q=fixture", ready: ".kbc-searchpage__input" },
  { slug: "inbox", path: () => "/~inbox", ready: ".kbc-topbar" },
  { slug: "settings", path: () => "/~settings", ready: ".kbc-topbar" },
  { slug: "collections", path: () => `/r/${REPO_NAME}/~collections`, ready: ".kbc-topbar" },
  { slug: "workspaces", path: () => `/r/${REPO_NAME}/~workspaces`, ready: ".kbc-topbar" },
  { slug: "reader-empty", path: () => `/r/${REPO_NAME}`, ready: ".kbc-topbar" },
  { slug: "reader-file", path: () => `/r/${REPO_NAME}/${KNOWN_FILE}`, ready: ".kbc-codeview" },
  { slug: "reader-split", path: () => `/r/${REPO_NAME}/${KNOWN_FILE}?pane2=${PANE2}`, ready: ".kbc-codeview" },
  { slug: "branches", path: () => `/r/${REPO_NAME}/~branches`, ready: ".kbc-topbar" },
  { slug: "todos", path: () => `/r/${REPO_NAME}/~todos`, ready: ".kbc-topbar" },
  { slug: "compare", path: () => `/r/${REPO_NAME}/~compare?from=main&to=${FEATURE_BRANCH}`, ready: ".kbc-topbar" },
  { slug: "reviews", path: () => `/r/${REPO_NAME}/~reviews`, ready: ".kbc-reviews__start" },
  { slug: "room-report", path: (id) => (id === null ? null : `/r/${REPO_NAME}/~reviews/${id}`), ready: "[data-kbc-review-title]" },
  {
    slug: "room-files",
    path: (id) => (id === null ? null : `/r/${REPO_NAME}/~reviews/${id}`),
    ready: "[data-kbc-review-title]",
    act: async (p) => {
      await p.locator('[data-kbc-review-view="files"]').click();
      await p.locator("[data-kbc-review-files]").waitFor({ state: "visible" });
    },
  },
  { slug: "review-diff", path: (id) => (id === null ? null : `/r/${REPO_NAME}/~reviews/${id}/diff`), ready: "[data-kbc-rdiff]" },
  {
    slug: "omnibox",
    path: () => `/r/${REPO_NAME}`,
    ready: ".kbc-topbar",
    act: async (p) => {
      // Same opener the omnibox specs use (Ctrl+K), retried until the listener is mounted.
      const dialog = p.getByRole("dialog", { name: "search" });
      await expect(async () => {
        if (!(await dialog.isVisible())) await p.keyboard.press("Control+k");
        await expect(dialog).toBeVisible({ timeout: 2_000 });
      }).toPass({ timeout: 15_000 });
    },
  },
];

let reviewId: number | null = null;
test.beforeAll(async ({ playwright }) => {
  if (!REPO_DIR) return;
  const request = await playwright.request.newContext();
  reviewId = await createReview(request, "phone2 desktop dom review").catch(() => null);
  await request.dispose();
});
test.afterAll(async ({ playwright }) => {
  if (reviewId === null) return;
  const request = await playwright.request.newContext();
  await request.delete(`${BASE}/api/reviews/${reviewId}`).catch(() => undefined);
  await request.dispose();
});

/** The structure-only serialisation described above. Runs in the page. */
async function normalised(page: Page): Promise<string> {
  return page.evaluate(() => {
    const SKIP = new Set(["script", "style", "link", "meta", "noscript", "template", "title", "head"]);
    // Async breadcrumb symbol trail: it appears once the symbol lookup answers, so its PRESENCE varies.
    const skipEl = (e: Element) => SKIP.has(e.tagName.toLowerCase()) || e.hasAttribute("data-kbc-breadcrumbs-symbols") || e.hasAttribute("data-kbc-annot-id") || e.classList.contains("kbc-linegutter-dot");
    const OPAQUE = new Set(["svg", "canvas", "iframe", "math"]);
    const KEEP_VALUE = new Set(["class", "role", "id", "data-testid", "data-kb-act"]);
    const clean = (name: string, v: string, el: Element): string =>
      name === "id" ? v.replace(/:r[0-9a-z]+:|_r_[0-9a-z]+_/gi, ":r:") : name === "class" ? v.split(/\s+/).filter((t) => t && t !== "is-focused" && t !== "cm-focused" && !(t === "is-on" && el.hasAttribute("data-kbc-rail-seg")) && !/^\u037c[0-9a-z]+$/.test(t)).join(" ") : v;
    const walk = (el: Element): string => {
      const tag = el.tagName.toLowerCase();
      const attrs: string[] = [];
      for (const a of [...el.attributes].sort((x, y) => (x.name < y.name ? -1 : 1))) {
        if (KEEP_VALUE.has(a.name)) attrs.push(`${a.name}="${clean(a.name, a.value, el)}"`);
        else if (a.name.startsWith("aria-") || a.name.startsWith("data-")) attrs.push(a.name);
      }
      const open = `<${tag}${attrs.length ? " " + attrs.join(" ") : ""}>`;
      // The co-change partners list fills from a lazy lookup that may land after the settle window.
      if (OPAQUE.has(tag) || el.matches(".kbc-bviews__rows") || (el.className && String(el.className).split(" ").includes("kbc-entity__partners"))) return `${open}</${tag}>`;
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

async function load(page: Page, path: string, r: Route): Promise<string> {
  await page.goto(`${BASE}${path}`);
  await page.locator(r.ready).first().waitFor({ state: "visible", timeout: 20_000 });
  if (r.act) await r.act(page);
  await page.waitForTimeout(1200);
  // Settle: late async decorations (gutters, highlight spans, counts) must not leak into the hash, so
  // wait until two reads 400 ms apart agree (bounded; a render that never settles fails the two-load check).
  let prev = await normalised(page);
  for (let i = 0; i < 12; i++) {
    await page.waitForTimeout(400);
    const cur = await normalised(page);
    if (cur === prev) return cur;
    prev = cur;
  }
  return prev;
}

for (const r of ROUTES) {
  test(`dom ${r.slug}`, async ({ page }, info) => {
    const path = r.path(reviewId);
    test.skip(path === null, "no review could be created for this route");
    const a = await load(page, path!, r);
    const b = await load(page, path!, r);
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

// DOMFLAKE2: CodeMirror adds `cm-focused` when the editor takes focus and generates `\u037c<n>` class names;
// neither may move the hash.
test("dom reader-split ignores editor focus and generated classes", async ({ page }) => {
  const route = ROUTES.find((r) => r.slug === "reader-split")!;
  const path = route.path(reviewId)!;
  const before = await load(page, path, route);
  // The LAST editor: the rail follows the focused pane (legitimate structure), and pane 2 is the one the route already
  // keeps selected, so only CodeMirror's own focus decoration changes.
  await page.locator(".cm-content").last().focus();
  await expect(page.locator(".cm-editor.cm-focused").first()).toBeVisible();
  const after = await normalised(page);
  if (after !== before) {
    const ta = before.split(/(?=<)/);
    const tb = after.split(/(?=<)/);
    let i = 0;
    while (i < ta.length && ta[i] === tb[i]) i++;
    console.log(`PHUI2-DOM-FOCUS-DIFF at tag ${i}: before=${JSON.stringify(ta.slice(Math.max(0, i - 2), i + 3).join("")).slice(0, 600)} after=${JSON.stringify(tb.slice(Math.max(0, i - 2), i + 3).join("")).slice(0, 600)}`);
  }
  expect(after, "editor focus changed the normalised markup").toBe(before);
  expect(before).toContain("cm-editor");
  expect(before).not.toMatch(/\u037c/);
});
