// The diagram renderer: the only module in this repo that runs mermaid. It does
// not fetch it. This frame has an opaque origin, so its requests carry no cookies,
// and a login proxy in front of the daemon answers each of them with its login
// page. The page around it fetches mermaid's own self-contained build and hands
// over the text (components/slate/sketchRenderer.ts); it is run here once, one
// initialise configures it, and every diagram after that reuses both.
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

let loaded: Mermaid | null = null;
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

/** Run mermaid's self-contained build, which names itself `globalThis.mermaid`. Throws when it did not. */
export function loadRenderer(code: string): void {
  const script = document.createElement("script");
  script.textContent = code;
  document.head.append(script);
  script.remove();
  const { mermaid } = globalThis as { mermaid?: Mermaid };
  if (!mermaid) throw new Error("the renderer's script did not run");
  loaded = mermaid;
}

async function drawNow({ source, theme, width }: SketchJob): Promise<SketchDrawing> {
  const id = `sketch-${++seq}`;
  try {
    if (!loaded) throw new Error("The diagram renderer did not load.");
    if (applied !== theme) initialize(loaded, theme);
    if (width !== undefined) document.body.style.width = `${width}px`;
    const { svg } = await loaded.render(id, source);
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
