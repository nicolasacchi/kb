// The sketch frame's entry — the SECOND Vite build input, and the only entry
// that reaches mermaid (through renderer.ts, on demand).
//
// It runs inside `<iframe sandbox="allow-scripts">` with NO
// allow-same-origin, so:
//   * there is no cookie, no localStorage/sessionStorage and no IndexedDB
//     to reach for (touching any of them throws in an opaque origin), and
//     this module deliberately touches none;
//   * `window.parent` is cross-origin, so the only channel is postMessage
//     with `targetOrigin: "*"` — there is no origin string to name from an
//     opaque origin, and the parent authenticates us by window identity
//     (`event.source === iframe.contentWindow`) rather than by origin.
//
// ONE FRAME DRAWS. Every opaque origin is its own world, so frames cannot share
// a module: a frame per diagram that each loaded mermaid would evaluate 3 MB of
// script per diagram. So the same page plays one of two parts, by its hash:
//   #renderer  the page's one hidden frame. Loads mermaid, answers
//              `{ render, source, theme, width }` with `{ rendered, svg | error }`.
//   (none)     a diagram's own visible frame. Never loads mermaid: it asks for
//              a renderer (`want`), says `ready` once there is one, hands its
//              source back as `{ draw, source, theme, width }` and shows the svg
//              text that comes back as `{ drawn, svg | error }`. Told there is no
//              renderer (`renderer: false`) it says so, and is still not ready.
// The parent (components/slate/sketchRenderer.ts) only passes those messages on.
// Opened as a page of its own (`window.parent === window`) there is nobody to
// ask, so it draws for itself.
//
// CVRICH1 - a source may also name a `theme` ("dark" | "light"; the
// Conversation view's figures send it, the slate board does not). A message
// without a theme leaves the dark default in place.

import { draw, loadRenderer, type SketchDrawing, type SketchTheme } from "./renderer";

const PROTOCOL = "kb-sketch/1";

interface Envelope {
  type?: unknown;
  source?: unknown;
  theme?: unknown;
  width?: unknown;
  render?: unknown;
  renderer?: unknown;
  drawn?: unknown;
  svg?: unknown;
  error?: unknown;
}

const root = document.getElementById("root")!;
const alone = window.parent === window;
let theme: SketchTheme = "dark";
/** Something can draw: this page itself, or the renderer its parent told it about. */
let up = alone;
/** The newest source this frame asked to have drawn; an older answer is dropped. */
let latest = 0;

function post(message: Record<string, unknown>): void {
  window.parent.postMessage({ type: PROTOCOL, ...message }, "*");
}

function postHeight(): void {
  // scrollHeight, not getBoundingClientRect: the parent caps at 480px and
  // scrolls beyond, so it wants the CONTENT height, not the current box.
  post({ height: Math.ceil(root.scrollHeight) + 2 });
}

function showText(message: string): void {
  const pre = document.createElement("pre");
  pre.className = "sketch-err";
  // textContent, never innerHTML — the message can quote the source.
  pre.textContent = message;
  root.replaceChildren(pre);
}

function showError(message: string): void {
  showText(message);
  postHeight();
}

function show(drawing: SketchDrawing): void {
  if ("error" in drawing) {
    showError(drawing.error);
    return;
  }
  // The svg is what mermaid produced under securityLevel "strict"
  // (DOMPurify-sanitised inside mermaid). Parse it as XML and adopt the ELEMENT
  // rather than assigning innerHTML, so nothing here is a string-to-markup sink
  // even inside the sandbox.
  const el = new DOMParser().parseFromString(drawing.svg, "image/svg+xml").documentElement;
  if (!el || el.nodeName === "parsererror") {
    showError("could not parse the rendered diagram");
    return;
  }
  root.replaceChildren(document.importNode(el, true));
  postHeight();
}

function onSource(source: string, named: unknown): void {
  // The parent re-sends the source with every theme change, so drawing it again
  // IS the re-render in the new theme. Anything but the two known names is
  // ignored (the current theme stands).
  if (named === "dark" || named === "light") {
    // A frame whose colour scheme differs from its embedder's is painted on an
    // opaque canvas (white under a light scheme, whatever the page around it
    // shows), so a named theme also names the frame's own scheme.
    document.documentElement.style.colorScheme = named;
    theme = named;
  }
  const id = ++latest;
  if (!alone) {
    post({ draw: id, source, theme, width: document.body.clientWidth });
    return;
  }
  void draw({ source, theme }).then((d) => {
    if (id === latest) show(d);
  });
}

function onFigureMessage(d: Envelope): void {
  if (d.renderer === true) {
    up = true;
    post({ ready: true });
  } else if (d.renderer === false) {
    // No height goes with it: a height says "drawn", and a parent that shows the
    // source in place of a silent frame must keep doing so.
    showText("The diagram renderer did not load.");
  } else if (typeof d.drawn === "number") {
    if (d.drawn !== latest) return;
    if (typeof d.svg === "string") show({ svg: d.svg });
    else if (typeof d.error === "string") show({ error: d.error });
  } else if (typeof d.source === "string" && up) {
    // Before `ready` a source is not taken: the parent answers `ready` with it.
    onSource(d.source, d.theme);
  }
}

function onRenderJob(d: Envelope): void {
  if (typeof d.render !== "number" || typeof d.source !== "string") return;
  const id = d.render;
  void draw({
    source: d.source,
    theme: d.theme === "light" ? "light" : "dark",
    width: typeof d.width === "number" ? d.width : undefined,
  }).then((drawing) => post({ rendered: id, ...drawing }));
}

const isRenderer = !alone && window.location.hash === "#renderer";

window.addEventListener("message", (e: MessageEvent) => {
  // Only the embedding parent can reach us; still, ignore anything that is
  // not our protocol envelope.
  if (e.source !== window.parent) return;
  const d = e.data as Envelope | null;
  if (!d || d.type !== PROTOCOL) return;
  if (isRenderer) onRenderJob(d);
  else onFigureMessage(d);
});

// Announce LAST, so a message that arrives in the same tick as the reply
// already has its listener attached.
if (isRenderer) {
  loadRenderer().then(
    () => post({ ready: true }),
    () => post({ failed: true }),
  );
} else if (!alone) {
  post({ want: true });
}
