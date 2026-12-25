import { useCallback, useEffect, useState, type RefObject } from "react";

/// The palette's and the results page's cursor is virtual: focus stays in the
/// input, so the browser never scrolls the marked row into view by itself.
/// Call the returned function whenever a KEY moves the cursor. The pointer
/// needs none of it (its row is under it already), and scrolling for it would
/// pull the list away from under the hand.
export function useFollowCursor(ref: RefObject<HTMLElement>): () => void {
  const [moves, setMoves] = useState(0);
  useEffect(() => {
    if (moves === 0) return;
    // Optional call: jsdom has no scrollIntoView.
    ref.current?.querySelector<HTMLElement>(".is-active")?.scrollIntoView?.({ block: "nearest" });
  }, [moves, ref]);
  return useCallback(() => setMoves((n) => n + 1), []);
}
