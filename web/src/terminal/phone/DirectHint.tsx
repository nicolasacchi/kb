// PHIN3 - the one-time notice that typing goes straight into the terminal. PHUI-TERM: it is a toast, not a row.
// It floats above the key bar for DIRECT_HINT_MS (or until the first key or tap) and takes no room in the dock,
// so showing it never moves the terminal or the chrome. Shown once per device while the pref is on (the
// default); never when it is off; a failing storage means "once per mount", never a loop. It never takes
// focus and never takes a tap (the dock sits above a live soft keyboard).

import { useEffect, useState, type ReactElement } from "react";
import { usePhoneDirectPref } from "./phoneDirectPref";

export const DIRECT_HINT_KEY = "kb.term.phoneDirectHint";
/** How long the toast stays when nothing else dismisses it. */
export const DIRECT_HINT_MS = 4000;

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
  const [shown, setShown] = useState(false);
  // Once per mount even when storage cannot remember it.
  const [done, setDone] = useState<boolean>(() => typeof window === "undefined" || seenBefore());
  const show = on && !done;
  useEffect(() => {
    if (!show) return;
    remember();
    setShown(true);
    const hide = (): void => {
      setShown(false);
      setDone(true);
    };
    const t = window.setTimeout(hide, DIRECT_HINT_MS);
    document.addEventListener("keydown", hide, true);
    document.addEventListener("pointerdown", hide, true);
    return () => {
      window.clearTimeout(t);
      document.removeEventListener("keydown", hide, true);
      document.removeEventListener("pointerdown", hide, true);
    };
  }, [show]);
  if (!on || !shown) return null;
  return (
    <div className="kb-drive__hint" data-testid="kb-drive-direct-hint" role="status">
      Typing goes straight into the terminal. Tap the keyboard key to switch it off.
    </div>
  );
}
