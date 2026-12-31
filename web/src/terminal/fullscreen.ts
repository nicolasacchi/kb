// FUTERMFULL — full screen for the page of a terminal. Pure decision logic plus thin DOM glue, injectable for
// tests; the page's one instance and its hooks are in `pageFullscreen.ts`.
//
// Two things make it, and they are two different elements. The CSS COVER is on the box that is to fill the
// window (the active pane's frame, `data-kb-cover`); this module only says when. The browser's own full screen
// is asked for on the ROOT element, whatever covers: so a view that is swapped, or a pane that is mounted anew,
// does not end it, and what the app draws beside the cover (messages, dialogs, Ctrl+K) is on screen.
//
// On the desktop the browser's own is used only where Esc can stay with the terminal, so that a short Esc reaches
// the agent and holding it exits. There are two ways to that: `navigator.keyboard.lock` (Chromium), and the
// `keyboardLock` option of the request itself (Firefox 151 and later). Everywhere else (an older Firefox, a
// missing API, a rejected promise) the cover is all there is. It binds no Escape and never uses CloseWatcher:
// Esc always reaches the agent. The cover begins before the browser is asked, so the page never flashes in
// between. On the phone it is the browser's own or nothing: the 100dvh sheet is the maximum already, and there is
// no Esc to hold.
//
// The state follows the browser: when it says that nothing is full screen any more (Esc held, Android's Back),
// the cover ends with it. This module sends nothing: the panel fits its grid by itself (`GridControls.tsx`).

export interface FsRequest {
  navigationUI?: "hide" | "show" | "auto";
  /** "browser": a short Escape goes to the page, and holding it exits. */
  keyboardLock?: "browser" | "none";
}

/** The element the browser is asked to show full screen. */
export interface FsRoot {
  requestFullscreen?: (options?: FsRequest) => Promise<void>;
}

export interface FsDoc {
  fullscreenElement?: unknown;
  fullscreenEnabled?: boolean;
  exitFullscreen?: () => Promise<void>;
  addEventListener(type: "fullscreenchange", cb: () => void): void;
}

export interface FsKeyboard {
  lock?: (keys: string[]) => Promise<void>;
  unlock?: () => void;
}

export interface FsNav {
  keyboard?: FsKeyboard;
}

/**
 * Whether the browser knows the `keyboardLock` option. It does not say, and one that does not know it shows the
 * page full screen without holding Escape. But one that knows it reads it, before anything else: so `probe`, an
 * element that can never be shown, is asked, and the read is noticed. Nothing is shown, whatever the answer.
 */
export function readsKeyboardLock(probe: FsRoot | undefined): boolean {
  let read = false;
  const options: FsRequest = {
    get keyboardLock() {
      read = true;
      return "none" as const;
    },
  };
  try {
    probe?.requestFullscreen?.(options)?.catch(() => {});
  } catch {
    // A refusal is the expected answer.
  }
  return read;
}

/** How Escape stays with the terminal: the Keyboard Lock API, the request's own option, or not at all. */
export type EscapeHold = "api" | "option" | null;

/** Native full screen is wanted only when Escape can be held (Esc stays with the terminal). */
export function nativeHold(
  nav: FsNav | undefined,
  doc: Pick<FsDoc, "fullscreenEnabled">,
  root: FsRoot,
  probe?: FsRoot,
): EscapeHold {
  if (doc.fullscreenEnabled === false || typeof root.requestFullscreen !== "function") return null;
  if (typeof nav?.keyboard?.lock === "function") return "api";
  return readsKeyboardLock(probe) ? "option" : null;
}

/**
 * The phone's button: element fullscreen must exist (Android Chrome; iPhone Safari has none, so no button).
 */
export function phoneFullscreenAvailable(
  doc: Pick<FsDoc, "fullscreenEnabled"> & { documentElement?: Partial<FsRoot> },
): boolean {
  return doc.fullscreenEnabled === true && typeof doc.documentElement?.requestFullscreen === "function";
}

export interface FsState {
  /** Full screen: the browser's own, or the cover alone. */
  readonly on: boolean;
  /** The browser's own. */
  readonly native: boolean;
  /** The browser was asked and has not answered: the window's size is not the final one yet. */
  readonly entering: boolean;
}

export const FS_OFF: FsState = { on: false, native: false, entering: false };

export interface FsOptions {
  root: FsRoot;
  doc: FsDoc;
  nav?: FsNav;
  /** An element of a document that no window shows, for `readsKeyboardLock`. */
  probe?: FsRoot;
  /** Called after every change of the state. */
  onChange: (state: FsState) => void;
}

export interface FsControl {
  /** `phone`: the browser's own or nothing, and no hold on Escape. */
  enter(phone: boolean): Promise<void>;
  exit(): Promise<void>;
  /** The other one of the two; nothing while the browser has not answered. */
  toggle(phone: boolean): void;
}

export function createFullscreen(o: FsOptions): FsControl {
  const { root, doc, nav, probe } = o;
  let last = FS_OFF;
  let cover = false;
  let native = false;
  let entering = false;
  /** Left before the browser answered: what it still grants is given back at once. */
  let dropped = false;
  let holdEscape = false;
  let locked = false;

  const publish = (): void => {
    const next: FsState = { on: native || cover, native, entering };
    if (next.on === last.on && next.native === last.native && next.entering === last.entering) return;
    last = next;
    o.onChange(next);
  };
  const unlock = (): void => {
    if (!locked) return;
    locked = false;
    try {
      nav?.keyboard?.unlock?.();
    } catch {
      // best effort
    }
  };
  const lock = (): void => {
    if (!holdEscape || locked || typeof nav?.keyboard?.lock !== "function") return;
    locked = true;
    try {
      void nav.keyboard.lock(["Escape"]).catch(() => {
        locked = false;
      });
    } catch {
      locked = false;
    }
  };
  const giveBack = async (): Promise<void> => {
    try {
      await doc.exitFullscreen?.();
    } catch {
      // the change event settles it
    }
  };

  const follow = (): void => {
    const el = doc.fullscreenElement ?? null;
    if (el === root) {
      if (dropped) return void giveBack();
      native = true;
      entering = false;
      lock();
    } else if (el === null) {
      // Another element's full screen that ended is not ours.
      if (!native) return;
      native = false;
      cover = false;
      unlock();
    } else return;
    publish();
  };
  doc.addEventListener("fullscreenchange", follow);

  const control: FsControl = {
    async enter(phone) {
      if (last.on || entering) return;
      const hold = phone ? null : nativeHold(nav, doc, root, probe);
      const usable = phone ? doc.fullscreenEnabled !== false && typeof root.requestFullscreen === "function" : hold !== null;
      holdEscape = hold === "api";
      cover = !phone;
      if (!usable) return publish();
      entering = true;
      dropped = false;
      publish();
      try {
        await root.requestFullscreen!(hold === "option" ? { navigationUI: "hide", keyboardLock: "browser" } : { navigationUI: "hide" });
        // The change event drives the state; a browser that resolves without firing one still gets it.
        if (doc.fullscreenElement === root) follow();
      } catch {
        // Refused: on the desktop the cover is there already.
      } finally {
        entering = false;
        dropped = false;
        publish();
      }
    },
    async exit() {
      if (entering) dropped = true;
      if (native) {
        await giveBack();
        // A browser that left without firing the event, and one that would not leave: the state is what it shows.
        if (doc.fullscreenElement !== root) follow();
        return;
      }
      cover = false;
      publish();
    },
    toggle(phone) {
      if (entering) return;
      void (last.on ? control.exit() : control.enter(phone));
    },
  };
  return control;
}
