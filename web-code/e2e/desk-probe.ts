import { expect, type Page, type TestInfo } from "@playwright/test";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createReview } from "./phone2-probe";

// DESKUI unit DK-U0p - the DESKTOP layout probe helpers for the kb-code SPA (own copy of
// tests/e2e/fixtures/desk-probe.ts; the two e2e packages share no module, keep the API identical).
//
// A probe is MEASUREMENT plus a ratchet: it reads boxes with getBoundingClientRect at 1280x720 and
// 1920x1080 (fine pointer, Chromium), prints one greppable line per row prefixed `DESKUI0-PROBE`, and
// attaches JSON. Rows are compared with the committed caps file (`desk-caps.json`): a unit that
// shrinks a region lowers its row in ONE commit; CI fails any row above its cap and any row that
// vanished. A region that does not exist reports `null`; only a region flagged `must` fails a case
// (it stands for "the page did not render at all").
//
// Nothing here imports the phone probe helpers (they are frozen and force touch).

export type Box = { x: number; y: number; w: number; h: number };
export type Region = {
  sel: string;
  /** Report every match (boxes), not just the first. */
  all?: boolean;
  /** Report the parent of the first match. */
  parent?: boolean;
  /** The region must exist, or the case fails. */
  must?: boolean;
};
export type Row = { surface: string; size: string; region: string; box: Box | null; boxes?: Box[] };
export type RowSet = { version: 1; rows: Row[] };
export type Size = { width: number; height: number };

export const PREFIX = "DESKUI0-PROBE";
export const SIZES: Size[] = [
  { width: 1280, height: 720 },
  { width: 1920, height: 1080 },
];
export const APP = "kbc";

export const sizeLabel = (s: Size): string => `${s.width}x${s.height}`;
const key = (r: Pick<Row, "surface" | "size" | "region">): string => `${r.surface} | ${r.size} | ${r.region}`;

// ---------------------------------------------------------------- stored files

const here = join(__dirname);
export const BASELINE_PATH = join(here, "desk-baseline.json");
export const CAPS_PATH = join(here, "desk-caps.json");

export function readRowSet(path: string): RowSet {
  const j = JSON.parse(readFileSync(path, "utf8")) as RowSet;
  if (j.version !== 1 || !Array.isArray(j.rows)) throw new Error(`${path}: not a desk row set (version 1)`);
  return j;
}

/** Where every probed surface leaves its rows, so the cap checks survive a worker restart (retries). */
// The run id is minted once in the runner process (the spec file is loaded there before workers fork, and
// workers inherit the env), so a worker restart keeps its rows while a fresh run never reads a stale one.
process.env.DESK_PROBE_RUN ??= `${process.pid}-${Date.now()}`;
export const ROWS_DIR = join(tmpdir(), `desk-probe-${APP}-${process.env.DESK_PROBE_RUN}`);

function persist(surface: string, rows: Row[]): void {
  mkdirSync(ROWS_DIR, { recursive: true });
  writeFileSync(join(ROWS_DIR, `${surface.replace(/[^a-z0-9]+/gi, "-")}.json`), JSON.stringify(rows));
}

/** Every row any surface of this run persisted. */
export function loadRun(): Row[] {
  if (!existsSync(ROWS_DIR)) return [];
  return readdirSync(ROWS_DIR)
    .filter((f) => f.endsWith(".json"))
    .flatMap((f) => JSON.parse(readFileSync(join(ROWS_DIR, f), "utf8")) as Row[]);
}

// ---------------------------------------------------------------- cap logic (pure)

/** The extent a cap is about: the box, or for an `all` row the largest w and the largest h. */
export function extent(r: Row): { w: number; h: number } | null {
  if (r.boxes && r.boxes.length > 0) return { w: Math.max(...r.boxes.map((b) => b.w)), h: Math.max(...r.boxes.map((b) => b.h)) };
  return r.box ? { w: r.box.w, h: r.box.h } : null;
}

const fmt = (e: { w: number; h: number } | null): string => (e ? `${e.w}x${e.h}` : "null");

/** Violations of `caps` by a run: a row above its cap, a row missing, a region gone. Empty = pass. */
export function assertCaps(rows: Row[], caps: RowSet): string[] {
  const out: string[] = [];
  const have = new Map(rows.map((r) => [key(r), r]));
  for (const cap of caps.rows) {
    const got = have.get(key(cap));
    if (!got) {
      out.push(`${key(cap)}: row missing`);
      continue;
    }
    const c = extent(cap);
    if (c === null) continue; // a null cap names a region that did not exist: nothing to hold
    const g = extent(got);
    if (g === null) {
      out.push(`${key(cap)}: region absent (cap ${fmt(c)})`);
      continue;
    }
    if (g.h > c.h) out.push(`${key(cap)}: h ${g.h} above cap ${c.h}`);
    if (g.w > c.w) out.push(`${key(cap)}: w ${g.w} above cap ${c.w}`);
  }
  return out;
}

/** A caps file may only lower rows: every cap row exists in the baseline and is <= it per numeric field. */
export function capsWithinBaseline(caps: RowSet, baseline: RowSet): string[] {
  const out: string[] = [];
  const base = new Map(baseline.rows.map((r) => [key(r), r]));
  for (const cap of caps.rows) {
    const b = base.get(key(cap));
    if (!b) {
      out.push(`${key(cap)}: cap row has no baseline row`);
      continue;
    }
    const be = extent(b);
    const ce = extent(cap);
    if (be === null && ce !== null) out.push(`${key(cap)}: cap ${fmt(ce)} where the baseline region was absent`);
    if (be !== null && ce === null) out.push(`${key(cap)}: cap dropped (baseline ${fmt(be)})`);
    if (be !== null && ce !== null) {
      if (ce.h > be.h) out.push(`${key(cap)}: cap h ${ce.h} above baseline ${be.h}`);
      if (ce.w > be.w) out.push(`${key(cap)}: cap w ${ce.w} above baseline ${be.w}`);
    }
  }
  return out;
}

/** Rows of `surface` in a stored set. */
export const rowsOf = (set: RowSet, surface: string): Row[] => set.rows.filter((r) => r.surface === surface);

// ---------------------------------------------------------------- measuring

export async function measure(
  page: Page,
  regions: Record<string, Region>,
): Promise<Record<string, { box: Box | null; boxes?: Box[] }>> {
  return page.evaluate((regs) => {
    const rect = (e: Element) => {
      const r = e.getBoundingClientRect();
      const q = (n: number) => Math.round(n * 10) / 10;
      return { x: q(r.x), y: q(r.y), w: q(r.width), h: q(r.height) };
    };
    const out: Record<string, { box: Box | null; boxes?: Box[] }> = {};
    for (const [name, r] of Object.entries(regs)) {
      let els = [...document.querySelectorAll(r.sel)];
      if (r.parent) els = els.slice(0, 1).map((e) => e.parentElement!).filter(Boolean);
      const boxes = els.map(rect);
      out[name] = r.all ? { box: boxes[0] ?? null, boxes } : { box: boxes[0] ?? null };
    }
    return out;
  }, regions as never) as never;
}

/** document.scrollWidth minus the viewport width (0 = the page does not scroll sideways). */
export async function noHorizontalOverflow(page: Page): Promise<number> {
  return page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
}

/** The document's scroll extent against the viewport: `fits` = no vertical and no horizontal scroll. */
export async function scrollFits(page: Page): Promise<{ fits: boolean; sw: number; sh: number; iw: number; ih: number }> {
  return page.evaluate(() => {
    const d = document.documentElement;
    const sw = d.scrollWidth;
    const sh = d.scrollHeight;
    return { fits: sh <= window.innerHeight && sw <= window.innerWidth, sw, sh, iw: window.innerWidth, ih: window.innerHeight };
  });
}

/** Visible interactive boxes under `rootSel` that reach past the viewport (right > innerWidth or bottom > innerHeight). */
export async function controlsOutside(page: Page, rootSel: string, allow: string[] = []): Promise<string[]> {
  return page.evaluate(
    ({ rootSel, allow }) => {
      const root = document.querySelector(rootSel);
      if (!root) return [];
      const interactive = 'a[href], button, input:not([type="hidden"]), select, textarea, summary, [role="button"], [role="tab"], [role="link"], [role="menuitem"], [tabindex]:not([tabindex="-1"])';
      const name = (el: Element) => `${el.tagName.toLowerCase()}${[...el.classList].slice(0, 2).map((c) => `.${c}`).join("")}`;
      const out: string[] = [];
      for (const el of root.querySelectorAll(interactive)) {
        if (allow.some((a) => el.matches(a) || el.closest(a))) continue;
        const r = el.getBoundingClientRect();
        if (r.width === 0 || r.height === 0) continue;
        const cs = getComputedStyle(el);
        if (cs.visibility === "hidden" || cs.display === "none") continue;
        if (r.right > window.innerWidth + 0.5 || r.bottom > window.innerHeight + 0.5) {
          out.push(`${name(el)} right ${Math.round(r.right)} bottom ${Math.round(r.bottom)}`);
        }
      }
      return out;
    },
    { rootSel, allow },
  );
}

/** One aligned table, every line prefixed `DESKUI0-PROBE`: surface | size | region | x,y w x h. */
export function table(rows: Row[]): string {
  const f = (b: Box | null) => (b ? `${b.x},${b.y} ${b.w}x${b.h}` : "null");
  const head = ["surface", "size", "region", "x,y w x h"];
  const body = rows.map((r) => [
    r.surface,
    r.size,
    r.region,
    f(r.box) + (r.boxes && r.boxes.length > 1 ? `  (${r.boxes.length} boxes: ${r.boxes.map((b) => b.h).join("/")})` : ""),
  ]);
  const widths = head.map((_, i) => Math.max(head[i].length, ...body.map((l) => l[i].length)));
  const line = (cells: string[]) => cells.map((c, i) => c.padEnd(widths[i])).join(" | ");
  return [line(head), widths.map((w) => "-".repeat(w)).join("-+-"), ...body.map(line)].map((l) => `${PREFIX} ${l}`).join("\n");
}

export type Surface = {
  /** Row label; also the attachment name. */
  surface: string;
  /** Navigate and wait until the surface is drawn. Called once per size (the viewport is already set). */
  open: (page: Page, size: Size) => Promise<void>;
  regions: Record<string, Region>;
  /** Also record the document's scroll extent as a `document` row (use where the page is fixed-height chrome). */
  doc?: boolean;
  /** The document must not scroll vertically or horizontally at any size (banner cases). */
  fit?: boolean;
  /**
   * A baseline defect the later DESKUI units fix (a Spine wider than 1280, a toggle past the edge). Named
   * here with its reason, it does not fail the no-overflow / controls-inside checks; the surface gets a
   * `document` row instead, so the caps ratchet holds the defect from growing.
   */
  known?: string;
  /** Check `controlsOutside` under this root (a chrome root; not content that scrolls). */
  controlsRoot?: string;
  /** Selectors (or ancestors) exempt from `controlsOutside`: named scroll containers. */
  allow?: string[];
  /** Sizes to read; default SIZES. */
  sizes?: Size[];
  /** Runs at every size after the reading (extra probes). */
  after?: (page: Page, size: Size, rows: Row[]) => Promise<void>;
};

export type CaseResult = {
  rows: Row[];
  missing: string[];
  overflow: Record<string, number>;
  outside: Record<string, string[]>;
  fits: Record<string, boolean>;
};

/**
 * Run one surface at its sizes, print the table and one JSON line, attach `desk-<surface>.json`, persist
 * the rows, then assert: every `must` region exists, the page does not scroll sideways, no control
 * reaches outside the viewport. Returns the rows.
 */
export async function probeSurface(page: Page, info: TestInfo, s: Surface): Promise<Row[]> {
  const res: CaseResult = { rows: [], missing: [], overflow: {}, outside: {}, fits: {} };
  for (const size of s.sizes ?? SIZES) {
    const sz = sizeLabel(size);
    await page.setViewportSize(size);
    await s.open(page, size);
    await page.waitForTimeout(300);
    const m = await measure(page, s.regions);
    for (const [region, v] of Object.entries(m)) {
      res.rows.push({ surface: s.surface, size: sz, region, box: v.box, ...(v.boxes ? { boxes: v.boxes } : {}) });
    }
    const sf = await scrollFits(page);
    res.fits[sz] = sf.fits;
    if (s.doc || s.known) res.rows.push({ surface: s.surface, size: sz, region: "document", box: { x: 0, y: 0, w: sf.sw, h: sf.sh } });
    for (const [name, r] of Object.entries(s.regions)) if (r.must && m[name].box === null) res.missing.push(`${sz} ${name}`);
    res.overflow[sz] = await noHorizontalOverflow(page);
    res.outside[sz] = s.controlsRoot ? await controlsOutside(page, s.controlsRoot, s.allow ?? []) : [];
    if (s.after) await s.after(page, size, res.rows);
  }
  persist(s.surface, res.rows);
  console.log(table(res.rows));
  console.log(`${PREFIX} ${JSON.stringify({ surface: s.surface, rows: res.rows, overflow: res.overflow, scrollFits: res.fits, controlsOutside: res.outside })}`);
  await info.attach(`desk-${s.surface.replace(/[^a-z0-9]+/gi, "-")}.json`, {
    body: JSON.stringify(res.rows, null, 2),
    contentType: "application/json",
  });
  if (s.fit) expect(Object.entries(res.fits).filter(([, v]) => !v), `${s.surface}: document scrolls (size, fits)`).toEqual([]);
  expect(res.missing, `${s.surface}: always-present regions missing`).toEqual([]);
  if (s.known) {
    console.log(`${PREFIX} known baseline defect ${s.surface}: ${s.known} ${JSON.stringify({ overflow: res.overflow, outside: res.outside })}`);
  } else {
    expect(Object.entries(res.overflow).filter(([, v]) => v > 0), `${s.surface}: horizontal scroll (px past the viewport)`).toEqual([]);
    expect(Object.entries(res.outside).filter(([, v]) => v.length > 0), `${s.surface}: controls outside the viewport`).toEqual([]);
  }
  return res.rows;
}

/** Attach the aggregate `desktop-layout.json` (every row this run persisted) and print it as one line. */
export async function attachAggregate(info: TestInfo): Promise<void> {
  const rows = loadRun();
  console.log(`${PREFIX} ${JSON.stringify({ aggregate: true, rows })}`);
  await info.attach("desktop-layout.json", { body: JSON.stringify({ version: 1, rows }, null, 2), contentType: "application/json" });
}

/** The box of a region at a size, or null. */
export function boxOf(rows: Row[], surface: string, size: Size, region: string): Box | null {
  return rows.find((r) => r.surface === surface && r.size === sizeLabel(size) && r.region === region)?.box ?? null;
}

// ---------------------------------------------------------------- shared review data (not copied)

/**
 * A review of feature-x against main, the one seed the Room, the diff and the reviews inbox probes
 * need. It is `createReview` of the phone probe helpers (kb-code's review seed lives there, not in a
 * fixtures file); only that one function is imported, no phone layout helper.
 */
export { createReview };

// ---------------------------------------------------------------- Spine seeds (route intercepts, stateless)

export type Teardown = () => Promise<void>;

const json = (body: unknown) => ({ status: 200, contentType: "application/json", body: JSON.stringify(body) });

async function route(page: Page, pattern: string, handler: Parameters<Page["route"]>[1]): Promise<Teardown> {
  await page.route(pattern, handler);
  return async () => {
    await page.unroute(pattern, handler).catch(() => undefined);
  };
}

/** The selectors of the two seeded Spine chips (PresenceChip, TrailIndicator). */
export const TOPBAR_SEEDS = ["[data-kbc-topbar-presence]", "[data-kbc-trail-indicator]"];

/**
 * Presence (OL PRES3): the kb relay answers `kbc-presence/1` with `files` beats of two working
 * sessions, so the Spine's presence chip (`PresenceChip`, shown on a repo route) says `2 working`.
 * Source: `usePresence` -> `fetchPresence` -> `GET /api/kb/presence`.
 */
export async function seedPresence(page: Page, repo: string): Promise<Teardown> {
  const beat = (i: number, path: string) => ({ repo, path, session_id: `desk-presence-${i}`, harness: "claude", state: "working", age_secs: 5 + i });
  return route(page, "**/api/kb/presence*", (r) =>
    r.fulfill(json({ schema: "kbc-presence/1", available: true, now_unix: 1_760_000_000, files: [beat(1, "lib.rs"), beat(2, "caller.rs"), beat(3, "feature_x.rs")] })),
  );
}

/**
 * The trail-recording indicator (V74-L3b): `GET /api/trails/state` answers `enabled` and `recording`,
 * so the Spine renders `Recording`. (`TrailIndicator` reads enabled, mutable, mode, retention_days,
 * step_granularity_secs, modes_available and notes.)
 */
export async function seedTrailRecording(page: Page): Promise<Teardown> {
  return route(page, "**/api/trails/state", (r) =>
    r.request().method() !== "GET"
      ? r.fallback()
      : r.fulfill(
          json({
            enabled: true,
            mutable: true,
            mode: "recording",
            retention_days: 30,
            step_granularity_secs: 5,
            modes_available: ["off", "recording", "paused"],
            notes: ["desk probe seed"],
          }),
        ),
  );
}

/**
 * The quiet Spine: no presence line (relay unavailable) and no trail indicator (feature not permitted),
 * so a baseline row never depends on what earlier specs left in the shared daemon (trails.spec flips
 * the recording mode). Call BEFORE `goto`.
 */
export async function seedQuietSpine(page: Page): Promise<Teardown> {
  const downs = await Promise.all([
    route(page, "**/api/kb/presence*", (r) => r.fulfill(json({ schema: "kbc-presence/1", available: false, now_unix: 1_760_000_000, files: [] }))),
    route(page, "**/api/trails/state", (r) =>
      r.request().method() !== "GET"
        ? r.fallback()
        : r.fulfill(json({ enabled: false, mutable: false, mode: "off", retention_days: 0, step_granularity_secs: 5, modes_available: ["off"], notes: [] })),
    ),
  ]);
  return async () => {
    for (const d of downs) await d();
  };
}

/** How many of the seeded Spine chips are visible (2 when both are seeded and the page is a repo route). */
export async function visibleTopbarSeeds(page: Page): Promise<number> {
  let n = 0;
  for (const sel of TOPBAR_SEEDS) if (await page.locator(sel).first().isVisible().catch(() => false)) n += 1;
  return n;
}
