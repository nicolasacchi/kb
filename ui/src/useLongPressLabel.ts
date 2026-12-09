import {
  createElement,
  useCallback,
  useEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type MouseEvent as ReactMouseEvent,
  type ReactElement,
} from "react";
import "./longlabel.css";

/** Touch has no hover, so an icon-only control names itself on a long press:
 *  a 500 ms press shows its aria-label in a small label above it and swallows
 *  the context menu that press would otherwise raise. Never attaches to text
 *  controls, xterm, inputs or editable regions, and never to a mouse. */

export const LONG_PRESS_MS = 500;
/** Movement beyond this many CSS px cancels the press. */
export const LONG_PRESS_SLOP = 8;
/** How long the label stays after the finger lifts. */
export const LABEL_LINGER_MS = 1500;

const EXCLUDED = ".xterm, input, textarea, [contenteditable]";

/** The one browser-local flag behind the one-time "press and hold an icon to see its name" hint. It lives in
 *  `localStorage` only: it is not a setting, is absent from every `patchSettings` list, and is never synced to
 *  the daemon. Shared by both apps and the terminal (they share an origin per app, so once per browser per app). */
export const LONG_PRESS_HINT_KEY = "kb:longpress-hint-shown";

/** Set when storage is unavailable, so the hint still fires only once per page load. */
let hintedThisPage = false;

/** True exactly once per browser: the first call returns true and records the flag; later calls return false. */
export function takeLongPressHint(): boolean {
  if (hintedThisPage) return false;
  hintedThisPage = true;
  try {
    if (typeof localStorage === "undefined") return true;
    if (localStorage.getItem(LONG_PRESS_HINT_KEY) === "1") return false;
    localStorage.setItem(LONG_PRESS_HINT_KEY, "1");
  } catch {
    // Storage blocked: the page-level guard above still keeps it to once per load.
  }
  return true;
}

export function resetLongPressHintForTests(): void {
  hintedThisPage = false;
  try {
    if (typeof localStorage !== "undefined") localStorage.removeItem(LONG_PRESS_HINT_KEY);
  } catch {
    // ignore
  }
}

export type LongPressLabel = { text: string; x: number; y: number };

export type LongPressBind = {
  onPointerDown: (e: ReactPointerEvent<HTMLElement>) => void;
  onPointerMove: (e: ReactPointerEvent<HTMLElement>) => void;
  onPointerUp: (e: ReactPointerEvent<HTMLElement>) => void;
  onPointerCancel: (e: ReactPointerEvent<HTMLElement>) => void;
  onContextMenu: (e: ReactMouseEvent<HTMLElement>) => void;
};

/** True when the element is an icon-only control this hook may attach to. */
export function eligible(el: HTMLElement): boolean {
  if (el.closest(EXCLUDED)) return false;
  if ((el.textContent ?? "").trim() !== "") return false;
  return (el.getAttribute("aria-label") ?? "").trim() !== "";
}

export function useLongPressLabel(opts: {
  ms?: number;
  /** Called once per browser, the first time a label is shown by a long press. `ui/` has no toast, so the app
   *  wires its own surface here. */
  onHint?: () => void;
} = {}): { bind: LongPressBind; label: LongPressLabel | null } {
  const ms = opts.ms ?? LONG_PRESS_MS;
  const onHint = useRef(opts.onHint);
  onHint.current = opts.onHint;
  const [label, setLabel] = useState<LongPressLabel | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const hide = useRef<ReturnType<typeof setTimeout> | null>(null);
  const start = useRef<{ x: number; y: number } | null>(null);
  const shown = useRef(false);
  const stopScroll = useRef<(() => void) | null>(null);
  /** True from an eligible touch press until the finger lifts or the press is
   *  cancelled. Android Chrome raises its own contextmenu at about the same
   *  moment as our 500 ms timer, so the menu is swallowed for the whole press,
   *  not only after the label shows. */
  const pressing = useRef(false);

  const cancel = useCallback(() => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    start.current = null;
  }, []);

  const release = useCallback(() => {
    pressing.current = false;
    stopScroll.current?.();
    stopScroll.current = null;
  }, []);

  useEffect(
    () => () => {
      cancel();
      release();
      if (hide.current) clearTimeout(hide.current);
    },
    [cancel, release],
  );

  const onPointerDown = useCallback(
    (e: ReactPointerEvent<HTMLElement>) => {
      cancel();
      release();
      shown.current = false;
      if (hide.current) clearTimeout(hide.current);
      setLabel(null);
      if (e.pointerType === "mouse") return;
      const el = e.currentTarget;
      if (!eligible(el)) return;
      start.current = { x: e.clientX, y: e.clientY };
      pressing.current = true;
      // The label is fixed-positioned, so a scroll while the finger is down
      // would leave it adrift: scrolling cancels the press and hides the label.
      const onScroll = () => {
        cancel();
        if (shown.current) {
          shown.current = false;
          setLabel(null);
        }
      };
      window.addEventListener("scroll", onScroll, true);
      stopScroll.current = () => window.removeEventListener("scroll", onScroll, true);
      timer.current = setTimeout(() => {
        timer.current = null;
        const text = (el.getAttribute("aria-label") ?? "").trim();
        if (!text) return;
        const r = el.getBoundingClientRect();
        shown.current = true;
        setLabel({ text, x: r.left + r.width / 2, y: r.top });
        if (onHint.current && takeLongPressHint()) onHint.current();
      }, ms);
    },
    [cancel, release, ms],
  );

  const onPointerMove = useCallback(
    (e: ReactPointerEvent<HTMLElement>) => {
      const s = start.current;
      if (!s) return;
      if (Math.hypot(e.clientX - s.x, e.clientY - s.y) > LONG_PRESS_SLOP) cancel();
    },
    [cancel],
  );

  const lift = useCallback(() => {
    cancel();
    release();
    if (shown.current) {
      if (hide.current) clearTimeout(hide.current);
      hide.current = setTimeout(() => {
        shown.current = false;
        setLabel(null);
      }, LABEL_LINGER_MS);
    }
  }, [cancel, release]);

  const onPointerCancel = useCallback(() => {
    cancel();
    release();
    if (hide.current) clearTimeout(hide.current);
    shown.current = false;
    setLabel(null);
  }, [cancel, release]);

  const onContextMenu = useCallback((e: ReactMouseEvent<HTMLElement>) => {
    if (shown.current || pressing.current) e.preventDefault();
  }, []);

  return {
    bind: { onPointerDown, onPointerMove, onPointerUp: lift, onPointerCancel, onContextMenu },
    label,
  };
}

/** Renders the label the hook produced (nothing when null). Fixed-positioned
 *  above the pressed control; `role="status"` so it is announced. */
export function LongPressLabelView({ label }: { label: LongPressLabel | null }): ReactElement | null {
  if (!label) return null;
  return createElement(
    "div",
    {
      className: "kb-longlabel",
      role: "status",
      style: { left: label.x, top: label.y },
    },
    label.text,
  );
}
