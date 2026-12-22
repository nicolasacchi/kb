// The page's one diagram renderer, seen from the SPA.
//
// Every diagram is shown in its own sandboxed frame (Sketch.tsx), and a frame
// with an opaque origin can share nothing with another: if each one drew for
// itself, each one would load and evaluate its own 3 MB copy of mermaid. So the
// page keeps ONE more frame of the same document, hidden, and only that one
// loads mermaid. The diagram frames ask for their drawing, this module passes
// the request to the hidden frame and the svg text back.
//
// SECURITY: the hidden frame is `sandbox="allow-scripts"` with no
// allow-same-origin, exactly like the visible ones, and is authenticated the
// same way (`event.source === frame.contentWindow`). What passes through here is
// text in both directions: the SPA never parses the svg and never puts it in its
// own document, the frame that asked for it does.
//
// The frame is made the first time a diagram asks and stays for the life of the
// page, so scrolling a diagram away and back loads nothing again.

const PROTOCOL = "kb-sketch/1";

export interface SketchRequest {
  source: string;
  theme: string;
  /** The width in CSS px of the frame that will show the drawing. */
  width: number;
}
export type SketchAnswer = { svg: string } | { error: string };

interface RendererMessage {
  type?: unknown;
  ready?: unknown;
  failed?: unknown;
  rendered?: unknown;
  svg?: unknown;
  error?: unknown;
}

let frame: HTMLIFrameElement | null = null;
let ready = false;
let waiting: Array<() => void> = [];
const asked = new Map<number, (answer: SketchAnswer) => void>();
let seq = 0;

function onMessage(e: MessageEvent): void {
  if (!frame || !e.source || e.source !== frame.contentWindow) return;
  const d = e.data as RendererMessage | null;
  if (!d || d.type !== PROTOCOL) return;
  if (d.ready === true) {
    ready = true;
    const go = waiting;
    waiting = [];
    for (const f of go) f();
  } else if (d.failed === true) {
    // Its script graph did not load. Drop it, so the next diagram that asks tries
    // again; whoever is still waiting is served by that one.
    frame.remove();
    frame = null;
  } else if (typeof d.rendered === "number") {
    const answer = asked.get(d.rendered);
    asked.delete(d.rendered);
    if (typeof d.svg === "string") answer?.({ svg: d.svg });
    else answer?.({ error: typeof d.error === "string" ? d.error : "the diagram could not be drawn" });
  }
}

function ensureFrame(): void {
  if (frame?.isConnected) return;
  ready = false;
  frame = document.createElement("iframe");
  // EXACTLY "allow-scripts", as in Sketch.tsx.
  frame.setAttribute("sandbox", "allow-scripts");
  frame.setAttribute("aria-hidden", "true");
  frame.tabIndex = -1;
  frame.title = "diagram renderer";
  frame.src = "/sketch.html#renderer";
  // Invisible but laid out, and inside the viewport: mermaid measures its text,
  // and a browser may pause the frames of an iframe that is off screen or
  // `display: none`.
  Object.assign(frame.style, {
    position: "fixed",
    left: "0",
    top: "0",
    width: "320px",
    height: "240px",
    border: "0",
    opacity: "0",
    pointerEvents: "none",
  });
  window.addEventListener("message", onMessage);
  document.body.append(frame);
}

/** Resolves once the page's renderer can draw, making it first if there is none. Pending while it cannot. */
export function rendererReady(): Promise<void> {
  ensureFrame();
  return ready ? Promise.resolve() : new Promise((resolve) => waiting.push(resolve));
}

/** Have the page's renderer draw one diagram. */
export async function drawSketch({ source, theme, width }: SketchRequest): Promise<SketchAnswer> {
  await rendererReady();
  const id = ++seq;
  return new Promise((resolve) => {
    asked.set(id, resolve);
    frame?.contentWindow?.postMessage({ type: PROTOCOL, render: id, source, theme, width }, "*");
  });
}
