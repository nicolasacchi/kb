// With the switch on, the page he looks at asks once for what the last restart closed. The daemon starts nothing on
// its own: at power-on nobody looks, and a tab in the background, or a window without the focus, asks nothing.
// "Go on" is never sent from here.

import { useEffect, useRef } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { pageLook } from "../liveLook";
import { pressRestart } from "./restartApi";
import { keepNewer, useRestart } from "./useRestart";

const looksAtIt = (): boolean => document.visibilityState === "visible" && document.hasFocus();

export function ReopenAlone(): null {
  const qc = useQueryClient();
  const said = useRestart();
  const round = said?.alone === true && said.round !== undefined ? said.round.seen_unix : null;
  // The one it asked for: a failure is not tried again and again, the box has the button.
  const asked = useRef<number | null>(null);
  useEffect(() => {
    if (round === null) return undefined;
    const look = (): void => {
      if (asked.current === round || !looksAtIt()) return;
      asked.current = round;
      pressRestart("reopen", { auto: true, ...pageLook() }).then(
        (now) => {
          keepNewer(qc, now);
          void qc.invalidateQueries({ queryKey: ["terms"] }, { cancelRefetch: false });
        },
        () => undefined,
      );
    };
    look();
    window.addEventListener("focus", look);
    document.addEventListener("visibilitychange", look);
    return () => {
      window.removeEventListener("focus", look);
      document.removeEventListener("visibilitychange", look);
    };
  }, [qc, round]);
  return null;
}
