// FUTERMFIT — one terminal cell per px of font size, measured from the font
// the browser will actually paint (a hidden DOM probe, `line-height: normal`
// like xterm's own measure element), never from a constant ratio. The font
// may still be loading when this runs; callers re-measure after the webfont
// arrives (`fonts.ts`).
//
// The probe costs a forced layout (append, read the box, remove), and a fit
// runs it several times per terminal open, so a measurement is kept per
// document, device pixel ratio and font family (the probe always measures the
// normal weight, the one the grid is laid out in). A kept answer must equal
// what a new probe would measure:
//   * it is kept only when it was really measured (never the fallback) and the
//     document's FontFaceSet is not loading anything once the probe has been
//     laid out (the layout is what starts a face the probe needs), so the
//     measurement of a stand-in face is never reused. A face that failed is
//     settled too: its fallback is what there is;
//   * every `loadingdone` of the FontFaceSet drops all of them (one listener
//     per document).

export interface CellRatio {
  cellW: number;
  cellH: number;
}

/** What a monospace face roughly measures; used only when nothing can be measured. */
export const FALLBACK_CELL: CellRatio = { cellW: 0.6, cellH: 1.3 };

const PROBE_PX = 100;
const PROBE_CHARS = 20;

let caches = new WeakMap<Document, Map<string, CellRatio>>();

/** Test seam: forget every kept measurement (and the per-document listener bookkeeping). */
export function __resetCellCache(): void {
  caches = new WeakMap();
}

/** The document's FontFaceSet; jsdom and old engines have none. */
function fontsOf(doc: Document): FontFaceSet | undefined {
  return "fonts" in doc ? doc.fonts : undefined;
}

function cacheOf(doc: Document): Map<string, CellRatio> {
  const known = caches.get(doc);
  if (known) return known;
  const made = new Map<string, CellRatio>();
  caches.set(doc, made);
  fontsOf(doc)?.addEventListener("loadingdone", () => made.clear());
  return made;
}

/** Measure `family` in `doc`. A zero box (jsdom, a hidden tree) answers the fallback. */
export function measureCellRatio(doc: Document, family: string): CellRatio {
  const body = doc.body;
  if (!body) return FALLBACK_CELL;
  const face = family || "monospace";
  const cache = cacheOf(doc);
  const key = `${doc.defaultView?.devicePixelRatio ?? 1}|${face}`;
  const kept = cache.get(key);
  if (kept) return kept;
  const probe = doc.createElement("span");
  probe.setAttribute("aria-hidden", "true");
  const s = probe.style;
  s.position = "absolute";
  s.visibility = "hidden";
  s.pointerEvents = "none";
  s.whiteSpace = "pre";
  s.letterSpacing = "normal";
  s.lineHeight = "normal";
  s.fontFamily = face;
  s.fontSize = `${PROBE_PX}px`;
  probe.textContent = "W".repeat(PROBE_CHARS);
  body.appendChild(probe);
  try {
    const box = probe.getBoundingClientRect();
    const cellW = box.width / PROBE_CHARS / PROBE_PX;
    const cellH = box.height / PROBE_PX;
    if (!(cellW > 0) || !(cellH > 0) || !Number.isFinite(cellW) || !Number.isFinite(cellH)) return FALLBACK_CELL;
    const ratio: CellRatio = { cellW, cellH };
    if (fontsOf(doc)?.status !== "loading") cache.set(key, ratio);
    return ratio;
  } finally {
    probe.remove();
  }
}
