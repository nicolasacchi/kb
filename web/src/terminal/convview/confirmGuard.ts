// RUN - what the buttons share that run a command an answer shows: one gesture never both asks and
// confirms, an armed button lets go when the page is used elsewhere, and the list hears of it.

import {
  createContext,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type RefObject,
} from "react";

const takeKey = (e: KeyboardEvent): void => {
  e.preventDefault();
  e.stopPropagation();
};

/** Takes an Escape press: this keydown and its repeats while the key stays down, nothing after them. */
function takeEscape(first: KeyboardEvent): void {
  takeKey(first);
  const rest = (e: KeyboardEvent): void => {
    if (e.type === "keydown" && e.key === "Escape" && e.repeat) {
      takeKey(e);
      return;
    }
    document.removeEventListener("keydown", rest, true);
    document.removeEventListener("keyup", rest, true);
  };
  document.addEventListener("keydown", rest, true);
  document.addEventListener("keyup", rest, true);
}

/**
 * While `armed`, Escape and any other use of the page call `disarm`. The Escape that disarms does
 * only that, wherever the keyboard is: it is neither the view's close nor, typed in the terminal,
 * the agent's interrupt. The document's capture phase comes before every listener inside the page,
 * the terminal's own capture listener included. An Escape of an input method is left to it.
 */
export function useDisarmElsewhere(armed: boolean, btn: RefObject<HTMLButtonElement | null>, disarm: () => void): void {
  useEffect(() => {
    if (!armed) return;
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === "Escape") {
        if (!e.isComposing && e.keyCode !== 229) takeEscape(e);
        disarm();
      } else if (e.target !== btn.current) disarm();
    };
    const onPointer = (e: Event): void => {
      if (e.target instanceof Node && btn.current?.contains(e.target)) return;
      disarm();
    };
    document.addEventListener("keydown", onKey, true);
    document.addEventListener("pointerdown", onPointer, true);
    return () => {
      document.removeEventListener("keydown", onKey, true);
      document.removeEventListener("pointerdown", onPointer, true);
    };
  }, [armed, btn, disarm]);
}

/** What a block tells the list it stands in. The value is stable for the list's life. */
export interface ConvBlockHost {
  /** What the block shows of a command changed, and with it the block's height. */
  resized(): void;
  /** A button of the block is armed (true), or no longer: until then the list does not follow new turns. */
  hold(on: boolean): void;
}

/** Null outside a list. */
export const ConvBlockHostContext = createContext<ConvBlockHost | null>(null);

/** Tells the list about one two-step button. `shown` is a new value whenever its note or result is another one. */
export function useTellList(armed: boolean, shown: unknown): void {
  const list = useContext(ConvBlockHostContext);
  const last = useRef(shown);
  useLayoutEffect(() => {
    if (last.current === shown) return;
    last.current = shown;
    list?.resized();
  }, [list, shown]);
  useLayoutEffect(() => {
    if (!armed || !list) return;
    list.hold(true);
    return () => list.hold(false);
  }, [list, armed]);
}

/**
 * A confirm that comes sooner than this after the arm is ignored and the button stays armed: a
 * double tap, a key bounce or a repeating key is the gesture that armed, not a second decision.
 */
export const CONFIRM_DWELL_MS = 500;

/**
 * What keeps ONE gesture from both arming and confirming a two-step button. Its only clock is the
 * timer queue.
 */
export interface ConfirmGuard {
  /** Goes on the button: a held Enter or Space does not activate it. */
  keys: { onKeyDown(e: ReactKeyboardEvent<HTMLButtonElement>): void; onKeyUp(e: ReactKeyboardEvent<HTMLButtonElement>): void };
  /** A key is being held on the button: a click now is its repeat and neither arms nor confirms. */
  held(): boolean;
  /** The button armed: the dwell starts over. */
  armed(): void;
  /** The dwell since the arm has passed: a click may confirm. */
  ripe(): boolean;
  /** The button lost the focus, so the key's release will not be seen here. */
  release(): void;
  dispose(): void;
}

function makeConfirmGuard(): ConfirmGuard {
  let held = false;
  let ripe = false;
  let timer = 0;
  return {
    keys: {
      onKeyDown: (e) => {
        if (e.key !== "Enter" && e.key !== " ") return;
        // Browsers click a focused button on every repeat of Enter; the repeat is prevented here,
        // and a click that still follows it is dropped by `held`.
        held = e.repeat;
        if (e.repeat) e.preventDefault();
      },
      onKeyUp: (e) => {
        if (e.key === "Enter" || e.key === " ") held = false;
      },
    },
    held: () => held,
    armed: () => {
      ripe = false;
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        ripe = true;
      }, CONFIRM_DWELL_MS);
    },
    ripe: () => ripe,
    release: () => {
      held = false;
    },
    dispose: () => window.clearTimeout(timer),
  };
}

/** The guard of one two-step button, the same object for the button's life. */
export function useConfirmGuard(): ConfirmGuard {
  const [guard] = useState(makeConfirmGuard);
  useEffect(() => guard.dispose, [guard]);
  return guard;
}
