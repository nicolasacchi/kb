// The diagram renderer: the ONLY module in this repo that imports mermaid, and
// it does so on demand, once per document. One promise loads it, one initialise
// configures it, and every diagram after that reuses both.
//
// It runs in the sketch entry (main.ts) and nowhere else, so always inside the
// sandboxed, opaque-origin frame; see that file for which frame draws.
//
// mermaid runs with `securityLevel: "strict"` (HTML labels off, click handlers
// and `%%{init}%%` directives refused) and `htmlLabels: false`, so a post body
// cannot smuggle markup through a node label. `startOnLoad` is false: nothing
// renders until a source is handed over. A theme only picks which of mermaid's
// own built-in themes draws: every security setting is applied unchanged on each
// initialise.

import type { Mermaid } from "mermaid";

export type SketchTheme = "dark" | "light";
export type SketchDrawing = { svg: string } | { error: string };
export interface SketchJob {
  source: string;
  theme: SketchTheme;
  /** CSS px of the box the diagram will be shown in: some diagrams (gantt) lay out to it. */
  width?: number;
}

let loading: Promise<Mermaid> | null = null;
let applied: SketchTheme | null = null;
let seq = 0;
let tail: Promise<unknown> = Promise.resolve();

function initialize(mermaid: Mermaid, theme: SketchTheme): void {
  applied = theme;
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    htmlLabels: false,
    theme: theme === "light" ? "default" : "dark",
    flowchart: { htmlLabels: false },
    fontFamily: 'ui-sans-serif, system-ui, -apple-system, "Segoe UI", sans-serif',
  });
}

/** The renderer, loaded on the first call. Every call shares that one load. */
export function loadRenderer(): Promise<Mermaid> {
  loading ??= import("mermaid").then((m) => m.default);
  return loading;
}

async function drawNow({ source, theme, width }: SketchJob): Promise<SketchDrawing> {
  const id = `sketch-${++seq}`;
  try {
    const mermaid = await loadRenderer();
    if (applied !== theme) initialize(mermaid, theme);
    if (width !== undefined) document.body.style.width = `${width}px`;
    const { svg } = await mermaid.render(id, source);
    return { svg };
  } catch (e) {
    return { error: e instanceof Error ? e.message : String(e) };
  } finally {
    // mermaid leaves its measuring element in the page when a source does not
    // parse; in a frame that draws every diagram those would pile up.
    document.getElementById(`d${id}`)?.remove();
  }
}

/**
 * Draw one diagram. Jobs run one at a time, in the order asked: the theme is
 * mermaid's global state, so two themes must not overlap. Never rejects.
 */
export function draw(job: SketchJob): Promise<SketchDrawing> {
  const next = tail.then(() => drawNow(job));
  tail = next;
  return next;
}
