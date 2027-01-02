// The sketch frame's script. The build puts it INTO dist/sketch.html
// (`inlineSketch` in vite.config.ts), so the page is complete in one answer.
//
// NOTHING HERE MAY FETCH, and nothing may be split off into a file of its own:
// a request from an opaque origin carries no cookies, so a login proxy in front
// of the daemon answers it with its login page. The page's own document does get
// through (the browser sends it the cookies of the page around it), and the one
// large thing this needs, mermaid, is fetched by that page and handed over.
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
// a module: a frame per diagram that each ran mermaid would evaluate megabytes of
// script per diagram. So the same page plays one of two parts, by its hash:
//   #renderer  the page's one hidden frame. Asks for mermaid (`load`), runs the
//              `{ code }` it is handed, says `ready`, and answers
//              `{ render, source, theme, width }` with `{ rendered, svg | error }`.
//   (none)     a diagram's own visible frame. Never runs mermaid: it asks for
//              a renderer (`want`), says `ready` once there is one, hands its
//              source back as `{ draw, source, theme, width }` and shows the svg
//              text that comes back as `{ drawn, svg | error }`. Told there is no
//              renderer (`renderer: false`) it says so, and is still not ready.
// The parent (components/slate/sketchRenderer.ts) passes those messages on.
// Opened as a page of its own it has nobody to ask, and stays empty.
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
  code?: unknown;
  renderer?: unknown;
  drawn?: unknown;
  svg?: unknown;
  error?: unknown;
}

const root = document.getElementById("root")!;
let theme: SketchTheme = "dark";
/** The parent said there is a renderer. */
let up = false;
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

/**
 * A link would take this frame away from its drawing, and an image would be
 * fetched: neither keeps its address. Only a picture that is in the source itself
 * (a data: address) stays. Done before the svg is part of a page, so nothing has
 * been asked for yet.
 */
function unlink(svg: Element): void {
  for (const el of svg.querySelectorAll("a, image")) {
    for (const name of ["href", "xlink:href"]) {
      if (el.localName === "a" || !el.getAttribute(name)?.startsWith("data:")) el.removeAttribute(name);
    }
  }
}

function show(drawing: SketchDrawing): void {
  if ("error" in drawing) {
    showError(drawing.error);
    return;
  }
  // The svg is what mermaid produced under securityLevel "stricter" (it writes only
  // elements and attributes of its own list). Parse it as XML and adopt the ELEMENT
  // rather than assigning innerHTML, so nothing here is a string-to-markup sink
  // even inside the sandbox.
  const el = new DOMParser().parseFromString(drawing.svg, "image/svg+xml").documentElement;
  if (!el || el.nodeName === "parsererror") {
    showError("could not parse the rendered diagram");
    return;
  }
  unlink(el);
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
  latest += 1;
  post({ draw: latest, source, theme, width: document.body.clientWidth });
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

function onRendererMessage(d: Envelope): void {
  if (typeof d.code === "string") {
    try {
      loadRenderer(d.code);
      post({ ready: true });
    } catch {
      post({ failed: true });
    }
    return;
  }
  if (typeof d.render !== "number" || typeof d.source !== "string") return;
  const id = d.render;
  void draw({
    source: d.source,
    theme: d.theme === "light" ? "light" : "dark",
    width: typeof d.width === "number" ? d.width : undefined,
  }).then((drawing) => post({ rendered: id, ...drawing }));
}

const isRenderer = window.location.hash === "#renderer";

window.addEventListener("message", (e: MessageEvent) => {
  // Only the embedding parent can reach us; still, ignore anything that is
  // not our protocol envelope.
  if (e.source !== window.parent) return;
  const d = e.data as Envelope | null;
  if (!d || d.type !== PROTOCOL) return;
  if (isRenderer) onRendererMessage(d);
  else onFigureMessage(d);
});

// Announce LAST, so a message that arrives in the same tick as the reply
// already has its listener attached.
post(isRenderer ? { load: true } : { want: true });
