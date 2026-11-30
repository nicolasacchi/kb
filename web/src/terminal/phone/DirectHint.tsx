// PHINPREF - the one-time hint that direct typing exists. It shows while the pref is off and the
// operator has not dismissed it (or tried it) before; a failing storage means "once per mount",
// never a loop. It never takes focus (the dock sits above a live soft keyboard).

import { useEffect, useState, type ReactElement } from "react";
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
  const [on, setOn] = usePhoneDirectPref();
  const [seen, setSeen] = useState<boolean>(() => typeof window !== "undefined" && seenBefore());
  // Using the switch (or Settings) counts as having seen it.
  useEffect(() => {
    if (on && !seen) {
      remember();
      setSeen(true);
    }
  }, [on, seen]);
  if (on || seen) return null;
  // A real button acting on CLICK (a finger that lands on it while scrolling must not flip a
  // persistent pref, and a keyboard or switch user can reach it). pointerdown and mousedown only
  // cancel the default so the dock keeps focus (and the soft keyboard) as before.
  const noFocus = {
    onPointerDown: (e: { preventDefault(): void }) => e.preventDefault(),
    onMouseDown: (e: { preventDefault(): void }) => e.preventDefault(),
  };
  return (
    <div className="kb-drive__hint" data-testid="kb-drive-direct-hint" role="note">
      <span className="kb-drive__hint-text">You can type straight into the terminal.</span>
      <button
        type="button"
        className="kb-drive__key"
        data-testid="kb-drive-direct-hint-try"
        onClick={() => {
          remember();
          setSeen(true);
          setOn(true);
        }}
        {...noFocus}
      >
        Try it
      </button>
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
        Dismiss
      </button>
    </div>
  );
}
