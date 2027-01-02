// The diagram renderer: the only module in this repo that runs mermaid. It does
// not fetch it. This frame has an opaque origin, so its requests carry no cookies,
// and a login proxy in front of the daemon answers each of them with its login
// page. The page around it fetches mermaid's own self-contained build and hands
// over the text (components/slate/sketchRenderer.ts); it is run and configured here
// once, and every diagram after that reuses it.
//
// It runs in the sketch entry (main.ts) and nowhere else, so always inside the
// sandboxed, opaque-origin frame; see that file for which frame draws.
//
// mermaid runs with `securityLevel: "stricter"`: no click handlers, and no link or
// image with an address outside the daemon's own. The ones it still writes (relative
// addresses) lose theirs in main.ts. Its labels are svg text, never HTML, and a
// source cannot change the security settings. `startOnLoad` is false: nothing
// renders until a source is handed over. A drawing only adds the name of one of
// mermaid's own themes and its width to that.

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
let seq = 0;

/** Run mermaid's self-contained build, which names itself `globalThis.mermaid`, and configure it. Throws when it did not run. */
export function loadRenderer(code: string): void {
  const script = document.createElement("script");
  script.textContent = code;
  document.head.append(script);
  script.remove();
  const { mermaid } = globalThis as { mermaid?: Mermaid };
  if (!mermaid) throw new Error("the renderer's script did not run");
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: "stricter",
    fontFamily: 'ui-sans-serif, system-ui, -apple-system, "Segoe UI", sans-serif',
  });
  loaded = mermaid;
}

/** Draw one diagram. Never rejects. */
export async function draw({ source, theme, width }: SketchJob): Promise<SketchDrawing> {
  try {
    if (!loaded) throw new Error("The diagram renderer did not load.");
    const { svg } = await loaded.render(`sketch-${++seq}`, source, {
      config: {
        // The looks that were "default" and "dark" up to mermaid 12.
        theme: theme === "light" ? "classic" : "classic-dark",
        // The one diagram that lays out to a width.
        ...(width ? { gantt: { useWidth: width } } : {}),
      },
    });
    return { svg };
  } catch (e) {
    return { error: e instanceof Error ? e.message : String(e) };
  }
}
