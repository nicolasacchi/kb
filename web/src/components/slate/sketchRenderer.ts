// The page's one diagram renderer, seen from the SPA.
//
// Every diagram is shown in its own sandboxed frame (Sketch.tsx), and a frame
// with an opaque origin can share nothing with another: if each one drew for
// itself, each one would load and evaluate its own copy of mermaid, megabytes
// of it. So the page keeps ONE more frame of the same document, hidden, and only that one
// runs mermaid. The diagram frames ask for their drawing, this module passes
// the request to the hidden frame and the svg text back.
//
// THIS PAGE FETCHES MERMAID, the frame does not. A request from an opaque origin
// carries no cookies, so a login proxy in front of the daemon refuses it; one from
// here is an ordinary request of the web app, and the browser keeps the answer,
// which it does not for an opaque origin. It is mermaid's own self-contained build,
// a file of its own that is only ever text here: nothing imports it, this page
// never runs it, and the frame that asks (`load`) gets it as `{ code }`.
//
// SECURITY: the hidden frame is `sandbox="allow-scripts"` with no
// allow-same-origin, exactly like the visible ones, and is authenticated the
// same way (`event.source === frame.contentWindow`). What passes through here is
// text in both directions: the SPA never parses the svg and never puts it in its
// own document, the frame that asked for it does.
//
// The frame is made the first time a diagram asks and is kept while any diagram
// is on the page; the last one to go takes the frame and its timers with it.
//
// ONE FRAME IS ALSO ONE POINT OF FAILURE, so it is always replaceable: a frame
// that does not start, or that never answers a drawing, is thrown away on a
// deadline (a hung script cannot be interrupted from outside) and the next
// drawing gets a new one. Drawings are sent one at a time for that reason: only
// the one being drawn has a clock running, and only it fails when it runs out.

import mermaidUrl from "mermaid/dist/mermaid.min.js?url";

const PROTOCOL = "kb-sketch/1";

/**
 * How long a new renderer frame may take to report ready. A figure of the
 * Conversation view already shows its source after 8 s of silence
 * (ConvFigure.tsx, FRAME_READY_MS) and takes the note back on a late ready, so
 * this is far above that: giving up throws away a download still in progress.
 */
export const RENDERER_START_MS = 60_000;
/** How long one drawing may take. */
export const DRAW_DEADLINE_MS = 30_000;

const NOT_LOADED = "The diagram renderer did not load.";
const TOO_SLOW = "The diagram took too long to draw.";

export interface SketchRequest {
  /** The asking frame's own number for this drawing, handed back with the answer. */
  draw: number;
  source: string;
  theme: string;
  /** The width in CSS px of the frame that will show the drawing. */
  width: number;
}

/** One mounted diagram's line to the renderer. */
export interface RendererClient {
  /** Tell this diagram once there is a renderer (`renderer: true`), making one if there is none. */
  want(): void;
  /** Have one diagram drawn; answered with `drawn` and the svg text or an error. Replaces a request still queued. */
  draw(request: SketchRequest): void;
  /** The diagram is gone. */
  close(): void;
}

interface Client {
  reply: (message: Record<string, unknown>) => void;
  waiting: boolean;
}
interface Job {
  client: Client;
  request: SketchRequest;
}
interface RendererMessage {
  type?: unknown;
  load?: unknown;
  ready?: unknown;
  failed?: unknown;
  rendered?: unknown;
  svg?: unknown;
  error?: unknown;
}

const clients = new Set<Client>();
let queue: Job[] = [];
let running: { id: number; job: Job; timer: number } | null = null;
let frame: HTMLIFrameElement | null = null;
let ready = false;
let startTimer = 0;
let seq = 0;

function onMessage(e: MessageEvent): void {
  // The window check also drops whatever a discarded frame still had to say.
  if (!frame || !e.source || e.source !== frame.contentWindow) return;
  const d = e.data as RendererMessage | null;
  if (!d || d.type !== PROTOCOL) return;
  if (d.load === true) {
    void handOver(frame);
  } else if (d.ready === true) {
    window.clearTimeout(startTimer);
    ready = true;
    for (const c of clients) {
      if (!c.waiting) continue;
      c.waiting = false;
      c.reply({ renderer: true });
    }
    pump();
  } else if (d.failed === true) {
    startFailed();
  } else if (typeof d.rendered === "number" && d.rendered === running?.id) {
    if (typeof d.svg === "string") settle({ svg: d.svg });
    else settle({ error: typeof d.error === "string" ? d.error : "The diagram could not be drawn." });
  }
}

/** Fetch mermaid and give it to `asking`, unless that frame has been given up on meanwhile. */
async function handOver(asking: HTMLIFrameElement): Promise<void> {
  try {
    const r = await fetch(mermaidUrl);
    // A login that ran out is answered with a page, not with a script.
    if (!r.ok || !/javascript/.test(r.headers.get("content-type") ?? "")) throw new Error(NOT_LOADED);
    const code = await r.text();
    if (frame === asking) asking.contentWindow?.postMessage({ type: PROTOCOL, code }, "*");
  } catch {
    if (frame === asking) startFailed();
  }
}

function discardFrame(): void {
  window.clearTimeout(startTimer);
  window.removeEventListener("message", onMessage);
  frame?.remove();
  frame = null;
  ready = false;
}

function ensureFrame(): void {
  if (frame?.isConnected) return;
  discardFrame();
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
  startTimer = window.setTimeout(startFailed, RENDERER_START_MS);
}

/**
 * Mermaid could not be fetched, or the frame could not run it, or the frame said
 * nothing in time. Everyone waiting is told; a diagram that never had a renderer stays on the list, so the frame made for the
 * next one that asks still brings it back.
 */
function startFailed(): void {
  discardFrame();
  const failed = queue;
  queue = [];
  for (const c of clients) if (c.waiting) c.reply({ renderer: false });
  for (const { client, request } of failed) client.reply({ drawn: request.draw, error: NOT_LOADED });
}

/** Answer the drawing in progress and start the next. */
function settle(answer: { svg: string } | { error: string }): void {
  if (!running) return;
  const { job, timer } = running;
  window.clearTimeout(timer);
  running = null;
  if (clients.has(job.client)) job.client.reply({ drawn: job.request.draw, ...answer });
  pump();
}

/** Send the next queued drawing, if the renderer is up and idle. */
function pump(): void {
  if (running || queue.length === 0) return;
  ensureFrame();
  if (!ready) return;
  const job = queue.shift()!;
  const id = ++seq;
  const timer = window.setTimeout(() => {
    discardFrame();
    settle({ error: TOO_SLOW });
  }, DRAW_DEADLINE_MS);
  running = { id, job, timer };
  const { source, theme, width } = job.request;
  frame?.contentWindow?.postMessage({ type: PROTOCOL, render: id, source, theme, width }, "*");
}

/** Leave nothing behind once no diagram is on the page. */
function releaseIfUnused(): void {
  if (clients.size > 0) return;
  if (running) window.clearTimeout(running.timer);
  running = null;
  queue = [];
  discardFrame();
}

/** Join the page's renderer. `reply` posts a message to the diagram's own frame. */
export function connectRenderer(reply: Client["reply"]): RendererClient {
  const client: Client = { reply, waiting: false };
  clients.add(client);
  return {
    want() {
      ensureFrame();
      if (ready) reply({ renderer: true });
      else client.waiting = true;
    },
    draw(request) {
      queue = queue.filter((j) => j.client !== client);
      queue.push({ client, request });
      pump();
    },
    close() {
      clients.delete(client);
      queue = queue.filter((j) => j.client !== client);
      // After the current commit: one that swaps the only diagram for another
      // unmounts the old one first, and must not throw the renderer away.
      queueMicrotask(releaseIfUnused);
    },
  };
}
