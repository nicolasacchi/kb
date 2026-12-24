import { expect, type Page, type TestInfo } from "@playwright/test";

// PHUI2 unit 0b - the phone layout probe helpers for the kb SPA. FROZEN after the PH2-0B merge: later
// units consume this file, they do not edit it (a change here moves every unit's baseline).
//
// A probe is MEASUREMENT ONLY: it reads boxes with getBoundingClientRect at three phone sizes (and,
// for surfaces with a text input, with the soft keyboard modelled), prints one greppable line per row
// prefixed `PHUI2-PROBE`, and attaches JSON. A row whose region does not exist reports `null`; only a
// region flagged `must` fails the case (it stands for "the page did not render at all"). Sizes are
// never asserted here: the caps files of a later unit (RB1) turn rows into assertions.
//
// web-code carries its own copy (web-code/e2e/phone2-probe.ts), because the two e2e packages share no
// module. Keep the API identical.
//
// Specs using this file run with `test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] })`
// so `pointer: coarse` applies.

export type Box = { x: number; y: number; w: number; h: number };
export type Region = {
  sel: string;
  /** Report every match (boxes), not just the first. */
  all?: boolean;
  /** Report the parent of the first match. */
  parent?: boolean;
  /** The region must exist at the keyboard-closed reading, or the case fails. */
  must?: boolean;
};
export type Row = {
  surface: string;
  size: string;
  keyboard: string;
  region: string;
  box: Box | null;
  boxes?: Box[];
};
export type Size = { width: number; height: number };

export const PREFIX = "PHUI2-PROBE";
export const SIZES: Size[] = [
  { width: 390, height: 760 },
  { width: 360, height: 640 },
  { width: 412, height: 915 },
];
/** Visual-viewport heights of the soft keyboard states (layout and visual viewport shrink to this). */
export const KEYBOARDS = [480, 440];

/** Every row of every case this worker ran, for the aggregate `phone2-layout.json`. */
const aggregate: Row[] = [];

export const sizeLabel = (s: Size): string => `${s.width}x${s.height}`;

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

/** The soft keyboard, modelled: layout and visual viewport shrink to `height`, the screen keeps its size. */
export async function keyboard(page: Page, w: number, screenH: number, height: number): Promise<void> {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setDeviceMetricsOverride", {
    width: w,
    height,
    deviceScaleFactor: 1,
    mobile: true,
    screenWidth: w,
    screenHeight: screenH,
  });
  await expect.poll(() => page.evaluate(() => Math.round(window.visualViewport?.height ?? 0))).toBe(height);
  await page.waitForTimeout(500);
}

/** One aligned table, every line prefixed `PHUI2-PROBE`: surface | size | keyboard | region | x,y w x h. */
export function table(rows: Row[]): string {
  const fmt = (b: Box | null) => (b ? `${b.x},${b.y} ${b.w}x${b.h}` : "null");
  const head = ["surface", "size", "keyboard", "region", "x,y w x h"];
  const body = rows.map((r) => [
    r.surface,
    r.size,
    r.keyboard,
    r.region,
    fmt(r.box) + (r.boxes && r.boxes.length > 1 ? `  (${r.boxes.length} rows: ${r.boxes.map((b) => b.h).join("/")})` : ""),
  ]);
  const widths = head.map((_, i) => Math.max(head[i].length, ...body.map((l) => l[i].length)));
  const line = (cells: string[]) => cells.map((c, i) => c.padEnd(widths[i])).join(" | ");
  return [line(head), widths.map((w) => "-".repeat(w)).join("-+-"), ...body.map(line)].map((l) => `${PREFIX} ${l}`).join("\n");
}

/** One answer to a numbered measurement question: `PHUI2-PROBE Q5 <text>`. Use `null` for no data. */
export function answer(q: number, text: string): void {
  console.log(`${PREFIX} Q${q} ${text}`);
}

/** Take one reading of `regions` (rows pushed to `out` and to the aggregate). */
export async function take(
  page: Page,
  out: Row[],
  surface: string,
  size: Size,
  kb: string,
  regions: Record<string, Region>,
): Promise<Record<string, { box: Box | null; boxes?: Box[] }>> {
  const m = await measure(page, regions);
  for (const [region, v] of Object.entries(m)) {
    out.push({ surface, size: sizeLabel(size), keyboard: kb, region, box: v.box, ...(v.boxes ? { boxes: v.boxes } : {}) });
  }
  if (kb === "closed") {
    const missing = Object.entries(regions)
      .filter(([name, r]) => r.must && m[name].box === null)
      .map(([name]) => name);
    expect(missing, `${surface} ${sizeLabel(size)}: always-present regions missing`).toEqual([]);
  }
  return m;
}

export type Surface = {
  /** Row label; also the attachment name. */
  surface: string;
  /** Navigate and wait until the surface is drawn. Called once per size (the viewport is already set). */
  open: (page: Page, size: Size) => Promise<void>;
  regions: Record<string, Region>;
  /** Also take the two soft-keyboard readings, once, at the first size. */
  keyboard?: boolean;
  /** Runs once after the keyboard-closed reading and before the keyboard states (focus the field). */
  beforeKeyboard?: (page: Page) => Promise<void>;
  /** Sizes to read; default SIZES. */
  sizes?: Size[];
  /** Runs at every size after the reading (answers to numbered questions, extra probes). */
  after?: (page: Page, size: Size, rows: Row[]) => Promise<void>;
};

/** Run one surface at its sizes, print the table, attach `phone2-<surface>.json`. Returns the rows. */
export async function probeSurface(page: Page, info: TestInfo, s: Surface): Promise<Row[]> {
  const rows: Row[] = [];
  const sizes = s.sizes ?? SIZES;
  for (const size of sizes) {
    await page.setViewportSize(size);
    await s.open(page, size);
    await page.waitForTimeout(300);
    await take(page, rows, s.surface, size, "closed", s.regions);
    if (s.after) await s.after(page, size, rows);
  }
  if (s.keyboard) {
    const size = sizes[0];
    await page.setViewportSize(size);
    await s.open(page, size);
    await page.waitForTimeout(300);
    if (s.beforeKeyboard) await s.beforeKeyboard(page);
    for (const h of KEYBOARDS) {
      await keyboard(page, size.width, size.height, h);
      await take(page, rows, s.surface, size, `vvh${h}`, s.regions);
    }
  }
  aggregate.push(...rows);
  console.log(table(rows));
  await info.attach(`phone2-${s.surface.replace(/[^a-z0-9]+/gi, "-")}.json`, {
    body: JSON.stringify(rows, null, 2),
    contentType: "application/json",
  });
  return rows;
}

/** Attach the aggregate `phone2-layout.json` (every row this spec file produced). Call from a last test. */
export async function attachAggregate(info: TestInfo): Promise<void> {
  await info.attach("phone2-layout.json", { body: JSON.stringify(aggregate, null, 2), contentType: "application/json" });
}

/** The box of a region at a size and keyboard state, or null. */
export function boxOf(rows: Row[], surface: string, size: Size, region: string, kb = "closed"): Box | null {
  return rows.find((r) => r.surface === surface && r.size === sizeLabel(size) && r.region === region && r.keyboard === kb)?.box ?? null;
}

/** Interactive boxes under `rootSel` that are smaller than 44 px either way, minus those matching an `allow` selector. */
export async function sweepTargets(page: Page, rootSel: string, allow: string[] = []): Promise<{ sel: string; w: number; h: number }[]> {
  return page.evaluate(
    ({ rootSel, allow }) => {
      const root = document.querySelector(rootSel);
      if (!root) return [];
      const interactive = 'a[href], button, input:not([type="hidden"]), select, textarea, summary, [role="button"], [role="tab"], [role="link"], [role="menuitem"], [tabindex]:not([tabindex="-1"])';
      const name = (el: Element) => {
        const cls = [...el.classList].slice(0, 2).map((c) => `.${c}`).join("");
        const id = (el as HTMLElement).dataset.testid ? `[data-testid=${(el as HTMLElement).dataset.testid}]` : "";
        return `${el.tagName.toLowerCase()}${cls}${id}`;
      };
      const out: { sel: string; w: number; h: number }[] = [];
      for (const el of root.querySelectorAll(interactive)) {
        if (allow.some((a) => el.matches(a))) continue;
        const r = el.getBoundingClientRect();
        if (r.width === 0 || r.height === 0) continue;
        const cs = getComputedStyle(el);
        if (cs.visibility === "hidden" || cs.display === "none") continue;
        if (r.width < 43.5 || r.height < 43.5) out.push({ sel: name(el), w: Math.round(r.width * 10) / 10, h: Math.round(r.height * 10) / 10 });
      }
      return out;
    },
    { rootSel, allow },
  );
}

/** document.scrollWidth minus the viewport width (0 = the page does not scroll sideways). */
export async function noHorizontalOverflow(page: Page): Promise<number> {
  return page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
}

export type CornerSample = { at: string; hit: "self" | "descendant" | "other" | "none"; by: string };

/** `elementFromPoint` at the four corners (2 px in) and the centre of the first visible `sel`. null = no such element. */
export async function cornerSamples(page: Page, sel: string, opts: { scrollIntoView?: boolean } = {}): Promise<{ box: Box; samples: CornerSample[] } | null> {
  return page.evaluate(({ sel, scrollIntoView }) => {
    const el = [...document.querySelectorAll(sel)].find((e) => {
      const r = e.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    });
    if (!el) return null;
    // GLANCE5: opt-in (sessions only): a page that grows (live rows above the list) can leave the control below the fold.
    // The fold is the tab bar's top edge, and the Spine's bottom edge above: both bars are laid over the page.
    const r0 = el.getBoundingClientRect();
    const spine = document.querySelector(".kb-head")?.getBoundingClientRect();
    const bar = document.querySelector(".kb-tabbar")?.getBoundingClientRect();
    const from = Math.max(0, spine?.bottom ?? 0);
    const to = bar && bar.height > 0 ? bar.top : window.innerHeight;
    if (scrollIntoView && (r0.top < from || r0.bottom > to)) (el as HTMLElement).scrollIntoView({ block: "center" });
    const r = el.getBoundingClientRect();
    const q = (n: number) => Math.round(n * 10) / 10;
    const pts: [string, number, number][] = [
      ["top-left", r.left + 2, r.top + 2],
      ["top-right", r.right - 2, r.top + 2],
      ["bottom-left", r.left + 2, r.bottom - 2],
      ["bottom-right", r.right - 2, r.bottom - 2],
      ["centre", r.left + r.width / 2, r.top + r.height / 2],
    ];
    const samples = pts.map(([at, x, y]) => {
      const hit = document.elementFromPoint(x, y);
      const by = hit ? `${hit.tagName.toLowerCase()}${[...hit.classList].slice(0, 2).map((c) => `.${c}`).join("")}` : "none";
      const kind = !hit ? "none" : hit === el ? "self" : el.contains(hit) ? "descendant" : "other";
      return { at, hit: kind as "self" | "descendant" | "other" | "none", by };
    });
    return { box: { x: q(r.x), y: q(r.y), w: q(r.width), h: q(r.height) }, samples };
  }, { sel, scrollIntoView: !!opts.scrollIntoView });
}

/** `a b c` summary of corner samples for a Q line: every sample hit the element or a descendant, or the intruder. */
export function cornerSummary(c: { samples: CornerSample[] } | null): string {
  if (!c) return "null (no such element)";
  const bad = c.samples.filter((s) => s.hit === "other" || s.hit === "none");
  return bad.length === 0 ? "5/5 own" : bad.map((s) => `${s.at}->${s.by}`).join(", ");
}
