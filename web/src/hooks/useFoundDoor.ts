import { useCallback } from "react";
import { useLocation } from "react-router-dom";
import { rememberSaid, type Said } from "../lib/foundPlace";

export interface FoundDoor {
  to: string;
  state: { from: string; entry?: string };
  onClick: () => void;
}

/**
 * The props of a link from a result on this page. The arrow back of what it opens leads to this page again, as it is
 * now. `entry`: the page keeps its answer by this entry of the history.
 */
export function useFoundDoor(words: string, entry?: string): (href: string, said?: Omit<Said, "words">) => FoundDoor {
  const { pathname, search } = useLocation();
  return useCallback(
    (href, said) => ({
      to: href,
      state: { from: pathname + search, ...(entry === undefined ? {} : { entry }) },
      onClick: () => rememberSaid(href, { words, ...said }),
    }),
    [pathname, search, words, entry],
  );
}
