import { useEffect, useRef } from "react";
import { useLocation } from "react-router-dom";
import { useIsMobile } from "../../hooks/useIsMobile";
import { useKbs } from "../../hooks/useKbs";
import { pageKey, pageOf, sendPageOpened } from "../../lib/pageCount";

/// How long a page must stay, in a visible tab, before it counts. A redirect
/// passes through faster than this.
export const PAGE_SETTLE_MS = 1000;

/// Counts the pages that are opened (lib/pageCount.ts). Renders nothing, asks
/// for nothing of its own, no event stream.
export default function PageCounter(): null {
  const { pathname, search } = useLocation();
  const key = pageKey(pathname, search);
  const word = pageOf(pathname, search);
  // A bare "/" becomes the remembered corpus once the list of corpora is here
  // (useRememberedCorpus), and on a slow line that takes longer than the wait
  // below: until then the address is not settled.
  const { isFetched } = useKbs();
  const settled = word !== "front" || isFetched;
  const isMobile = useIsMobile();
  // Read when the beacon goes: a resized window is not a new opening.
  const phone = useRef(isMobile);
  phone.current = isMobile;
  const sent = useRef<string | null>(null);

  useEffect(() => {
    if (!settled) return;
    let timer: number | undefined;
    const arm = () => {
      window.clearTimeout(timer);
      if (sent.current === key || document.visibilityState !== "visible") return;
      timer = window.setTimeout(() => {
        sent.current = key;
        sendPageOpened(word, phone.current ? "phone" : "computer");
      }, PAGE_SETTLE_MS);
    };
    document.addEventListener("visibilitychange", arm);
    arm();
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", arm);
    };
  }, [key, word, settled]);

  return null;
}
