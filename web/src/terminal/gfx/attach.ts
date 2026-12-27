// T15 - the facade `TerminalPanel` talks to: one call wires the picture
// store, media cache, placeholder renderer and tap-to-open hit testing onto
// an xterm `Terminal`.
//
//   const gfx = attachGfx(term, { compact, bg, onOpenPicture });
//   frames:   imagedef -> gfx.onImageDef, gfxreset -> gfx.onGfxReset
//   joins:    gfx.onFullJoin() at the start of a FULL join (never a resume)
//   reset:    gfx.onReset() right after `term.reset()` (the seed's reset is applied)
//   seed:     gfx.markLive() once the seed is applied
//   theme:    gfx.setTheme(bg)
//   teardown: gfx.dispose()
//
// Loading policy: a def that arrives AFTER `markLive()` (a picture drawn
// right now) starts loading at once; a def from the seed batch loads only
// when its id has placeholder cells inside the prefetch window (one screen
// above the viewport through one below), re-evaluated as the user scrolls.
// A long scrollback with hundreds of pictures therefore never fetches them
// all at join. The window is scanned once per frame, by the renderer's pass:
// this facade reads the ids from that scan and never scans or schedules a
// frame of its own.

import type { Terminal } from "@xterm/xterm";
import type { ImageDefFrame } from "../wire";
import { ImageDefStore } from "./imageDefs";
import { FAILURE_COOLDOWN_MS, idsToPrefetch, MediaCache, type MediaCacheOptions } from "./media";
import { normalizeBg, PlaceholderRenderer, type GfxTerm, type Metrics, type ScannedCell } from "./renderer";

/** A tap on a picture: what the lightbox needs to show it. */
export interface OpenPicture {
  id: number;
  /** The picture's key in the `MediaCache` that shows it. */
  sha: string;
  mime: string;
  w: number;
  h: number;
  /** Shown under the picture; a picture of the terminal has none. */
  name?: string;
}

export interface AttachGfxOptions {
  /** `profile.scrollback <= 20000`: the smaller media budget. */
  compact: boolean;
  /** Terminal background (any CSS colour). */
  bg: string;
  onOpenPicture?: (p: OpenPicture) => void;
  fetchImpl?: typeof fetch;
  /** Test seams. */
  mediaOptions?: MediaCacheOptions;
  measure?: () => Metrics;
  now?: () => number;
  requestFrame?: (cb: () => void) => number;
  cancelFrame?: (handle: number) => void;
}

export interface GfxHandle {
  onImageDef(f: ImageDefFrame): void;
  onGfxReset(gen: number): void;
  /** FULL join only: store.clear() + media.forgetAll() + re-render. Never on a resume. */
  onFullJoin(): void;
  /**
   * The terminal was just reset (its buffer is empty): the picture layer is
   * taken down and the contrast held for the old pictures is returned. The
   * replay takes it again at its first placeholder run, or never.
   */
  onReset(): void;
  /** The seed is applied: later defs load immediately. */
  markLive(): void;
  setTheme(bg: string): void;
  /** The cell metrics changed (a font change): the pictures follow the cells. */
  notifyMetricsChanged(): void;
  dispose(): void;
  /** For the lightbox. */
  readonly media: MediaCache;
  readonly defs: ImageDefStore;
  readonly renderer: PlaceholderRenderer;
}

/** A tap is a press shorter than this ... */
export const TAP_MAX_MS = 500;
/** ... that moves less than this many css pixels. */
export const TAP_MAX_MOVE_PX = 6;

type HostTerm = GfxTerm & { hasSelection(): boolean };

/** What opens the picture under a point, by the element of the terminal that shows it. */
const openers = new WeakMap<Element, (clientX: number, clientY: number) => boolean>();

/**
 * Open the picture under a point and say whether there was one. For a view that owns the gestures
 * itself: the phone scroller captures the pointer, so the release never reaches the listeners below,
 * and only the scroller knows whether the touch was a tap.
 */
export function openPictureAt(terminal: Element | undefined, clientX: number, clientY: number): boolean {
  return (terminal !== undefined && openers.get(terminal)?.(clientX, clientY)) ?? false;
}

export function attachGfx(term: Terminal, opts: AttachGfxOptions): GfxHandle {
  // `Terminal` satisfies `GfxTerm` structurally except for the marker and
  // decoration option types (xterm's carry more members), hence the cast.
  const t = term as unknown as HostTerm;
  const now = opts.now ?? ((): number => performance.now());
  const defs = new ImageDefStore();
  const media = new MediaCache({ ...opts.mediaOptions, compact: opts.compact, fetchImpl: opts.fetchImpl });

  let live = false;
  let disposed = false;
  /** Seed-batch ids not yet requested. */
  const pendingSeed = new Set<number>();
  let openTimer: ReturnType<typeof setTimeout> | undefined;
  let retryTimer: ReturnType<typeof setTimeout> | undefined;

  /** The renderer's window scan: start the seed-batch pictures whose cells are in it. */
  const prefetch = (cells: readonly ScannedCell[]): void => {
    if (disposed || pendingSeed.size === 0) return;
    for (const id of idsToPrefetch(cells, [])) {
      if (!pendingSeed.delete(id)) continue;
      const def = defs.get(id);
      if (def !== undefined) void media.load(def.sha);
    }
  };
  const renderer = new PlaceholderRenderer(t, defs, media, {
    bg: normalizeBg(opts.bg),
    measure: opts.measure,
    requestFrame: opts.requestFrame,
    cancelFrame: opts.cancelFrame,
    onWindow: prefetch,
  });

  const subs = [
    defs.onChange(() => renderer.schedule()),
    media.onChange(() => {
      renderer.schedule();
      // A given-up load owes a retry after the cooldown even if the panel
      // sits idle: schedule one render for then (it re-asks via the cache).
      if (media.hasFailures && retryTimer === undefined && !disposed) {
        retryTimer = setTimeout(() => {
          retryTimer = undefined;
          if (!disposed) renderer.schedule();
        }, FAILURE_COOLDOWN_MS + 50);
      }
    }),
  ];

  // Tap to open: pointerdown/up on the screen element, capture + passive.
  const host = t.element;
  const screen = host?.querySelector<HTMLElement>(".xterm-screen") ?? null;
  let down: { x: number; y: number; at: number; pointer: number } | null = null;
  const onDown = (ev: PointerEvent): void => {
    if (ev.button !== undefined && ev.button !== 0) return;
    down = { x: ev.clientX, y: ev.clientY, at: now(), pointer: ev.pointerId };
  };
  const onUp = (ev: PointerEvent): void => {
    const start = down;
    down = null;
    if (start === null) return;
    if (ev.pointerId !== start.pointer) return;
    if (now() - start.at >= TAP_MAX_MS) return;
    if (Math.hypot(ev.clientX - start.x, ev.clientY - start.y) >= TAP_MAX_MOVE_PX) return;
    openAt(ev.clientX, ev.clientY);
  };
  const openAt = (x: number, y: number): boolean => {
    if (opts.onOpenPicture === undefined || t.hasSelection()) return false;
    const id = renderer.hitTest(x, y);
    if (id === null) return false;
    const def = defs.get(id);
    if (def === undefined) return false;
    const picture: OpenPicture = { id, sha: def.sha, mime: def.mime, w: def.w, h: def.h };
    // Open AFTER the `click` that follows this pointerup: the panel's host
    // click handler focuses the terminal, and a dialog opened (and focused)
    // synchronously would lose focus to it, leaving Esc going nowhere.
    openTimer = setTimeout(() => {
      openTimer = undefined;
      if (!disposed) opts.onOpenPicture?.(picture);
    }, 0);
    return true;
  };
  if (host) openers.set(host, openAt);
  screen?.addEventListener("pointerdown", onDown as EventListener, { capture: true, passive: true });
  screen?.addEventListener("pointerup", onUp as EventListener, { capture: true, passive: true });

  return {
    media,
    defs,
    renderer,
    onImageDef(f: ImageDefFrame): void {
      if (disposed) return;
      if (!defs.apply(f)) return;
      // A fresh announcement revives a sticky miss for these bytes.
      media.forget(f.sha256);
      // A seed-batch def waits for its cells: the pass the store change
      // scheduled looks for them.
      if (live) void media.load(f.sha256);
      else pendingSeed.add(f.id);
    },
    onGfxReset(gen: number): void {
      if (!disposed) defs.gfxReset(gen);
    },
    onFullJoin(): void {
      if (disposed) return;
      live = false;
      pendingSeed.clear();
      defs.clear();
      media.forgetAll();
      renderer.render();
    },
    onReset(): void {
      if (disposed) return;
      renderer.render();
      renderer.restoreContrastIfNoPictures();
    },
    markLive(): void {
      // Called on every state report while live: only the transition does anything.
      if (disposed || live) return;
      live = true;
      renderer.schedule();
    },
    setTheme(bg: string): void {
      if (!disposed) renderer.setTheme(normalizeBg(bg));
    },
    notifyMetricsChanged(): void {
      if (!disposed) renderer.notifyMetricsChanged();
    },
    dispose(): void {
      if (disposed) return;
      disposed = true;
      if (host) openers.delete(host);
      if (openTimer !== undefined) clearTimeout(openTimer);
      openTimer = undefined;
      if (retryTimer !== undefined) clearTimeout(retryTimer);
      retryTimer = undefined;
      for (const off of subs) off();
      screen?.removeEventListener("pointerdown", onDown as EventListener, { capture: true });
      screen?.removeEventListener("pointerup", onUp as EventListener, { capture: true });
      renderer.dispose();
      media.dispose();
      pendingSeed.clear();
    },
  };
}
