import { useState } from "react";
import { parseVisit, rotateVisit } from "../lib/frontpage";
import { visitKey } from "../lib/frontpageKeys";

/**
 * When the reader was here before, in unix seconds; null on a first visit. Once per mount: rotates the scope's visit
 * record (see `rotateVisit`), so it stays the same while they move around. The Library's list and its Front page share
 * the record.
 */
export function useVisitSince(scope: string | null): number | null {
  const [since] = useState<number | null>(() => {
    const key = visitKey(scope);
    let seen = false;
    try {
      seen = sessionStorage.getItem(key) === "1";
      sessionStorage.setItem(key, "1");
    } catch {
      /* no sessionStorage: treat every mount as the first of its session */
    }
    let stored: string | null = null;
    try {
      stored = localStorage.getItem(key);
    } catch {
      /* storage unavailable: no earlier visit is known */
    }
    const out = rotateVisit(parseVisit(stored), seen, Math.floor(Date.now() / 1000));
    if (!seen) {
      try {
        localStorage.setItem(key, JSON.stringify(out.state));
      } catch {
        /* the visit is just not remembered */
      }
    }
    return out.since;
  });
  return since;
}
