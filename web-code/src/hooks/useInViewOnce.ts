import { useCallback, useEffect, useRef, useState } from "react";

/// IntersectionObserver that flips `inView` true the first time the node
/// intersects, then disconnects. SSR / vitest (no `IntersectionObserver`)
/// fall back to `inView: true` so callers fetch eagerly rather than hang.
///
/// The margin is measured on the page scroller. Measured on the window it would do nothing: the scroller
/// clips the node first, so it only counts once it is really on screen.
export function useInViewOnce(rootMargin = "800px 0px"): {
  ref: (node: Element | null) => void;
  inView: boolean;
} {
  const ioAvailable =
    typeof window !== "undefined" && typeof IntersectionObserver === "function";
  const [inView, setInView] = useState(!ioAvailable);
  const seen = useRef(!ioAvailable);
  const observerRef = useRef<IntersectionObserver | null>(null);

  const ref = useCallback(
    (node: Element | null) => {
      observerRef.current?.disconnect();
      observerRef.current = null;
      if (!node || seen.current || !ioAvailable) return;
      const obs = new IntersectionObserver(
        (entries) => {
          if (!entries.some((e) => e.isIntersecting)) return;
          seen.current = true;
          setInView(true);
          obs.disconnect();
          observerRef.current = null;
        },
        { root: node.closest(".kbc-approute"), rootMargin },
      );
      observerRef.current = obs;
      obs.observe(node);
    },
    [ioAvailable, rootMargin],
  );

  useEffect(() => () => observerRef.current?.disconnect(), []);

  return { ref, inView };
}
