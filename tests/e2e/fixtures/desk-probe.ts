import { expect, type Page, type TestInfo } from "@playwright/test";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// DESKUI unit DK-U0p - the DESKTOP layout probe helpers for the kb SPA (own copy of
// web-code/e2e/desk-probe.ts; the two e2e packages share no module, keep the API identical).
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
export const APP = "kb";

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

/**
 * Resolve once every region's box has been identical across two reads taken two animation frames apart (a
 * condition, not a sleep): a layout still reflowing after late data (a count that widens the bar, a list that
 * fills the rail) is never measured mid-way. Bounded: after `maxReads` reads it returns and the caps decide.
 */
export async function layoutStable(page: Page, regions: Record<string, Region>, maxReads = 120): Promise<void> {
  let prev = "";
  for (let i = 0; i < maxReads; i++) {
    await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
    const now = JSON.stringify(await measure(page, regions));
    if (now === prev) return;
    prev = now;
  }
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
  /**
   * A condition wait in place of the fixed 300 ms settle: resolve once the surface's data has arrived (a
   * count text, a seeded list) AND its layout is stable (`layoutStable`). A surface without one keeps the sleep.
   */
  settle?: (page: Page, size: Size) => Promise<void>;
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
    if (s.settle) await s.settle(page, size);
    else await page.waitForTimeout(300);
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
