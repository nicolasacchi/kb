// PHIN3 - the one-time notice that typing goes straight into the terminal. It shows while the pref
// is on (the default) and the operator has not dismissed it before; never when it is off; a failing storage means "once per mount",
// never a loop. It never takes focus (the dock sits above a live soft keyboard).

import { useState, type ReactElement } from "react";
import { usePhoneDirectPref } from "./phoneDirectPref";

export const DIRECT_HINT_KEY = "kb.term.phoneDirectHint";

function seenBefore(): boolean {
  try {
    return window.localStorage.getItem(DIRECT_HINT_KEY) === "1";
  } catch {
    return false;
  }
}

function remember(): void {
  try {
    window.localStorage.setItem(DIRECT_HINT_KEY, "1");
  } catch {
    // shown once per mount instead
  }
}

export function DirectHint(): ReactElement | null {
  const [on] = usePhoneDirectPref();
  const [seen, setSeen] = useState<boolean>(() => typeof window !== "undefined" && seenBefore());
  if (!on || seen) return null;
  // A real button acting on CLICK (a finger that lands on it while scrolling must not dismiss it,
  // and a keyboard or switch user can reach it). pointerdown and mousedown only cancel the default
  // so the dock keeps focus (and the soft keyboard) as before.
  const noFocus = {
    onPointerDown: (e: { preventDefault(): void }) => e.preventDefault(),
    onMouseDown: (e: { preventDefault(): void }) => e.preventDefault(),
  };
  return (
    <div className="kb-drive__hint" data-testid="kb-drive-direct-hint" role="note">
      <span className="kb-drive__hint-text">Typing goes straight into the terminal. Tap Use composer below to switch it off.</span>
      <button
        type="button"
        className="kb-drive__key"
        data-testid="kb-drive-direct-hint-dismiss"
        onClick={() => {
          remember();
          setSeen(true);
        }}
        {...noFocus}
      >
        Got it
      </button>
    </div>
  );
}
