import { useCallback } from "react";
import { matchPath, useLocation } from "react-router-dom";
import { outsideDocuments } from "../lib/corpora";
import { useUrl } from "./useUrl";

/** The pages whose content is the corpus in `?kb=`. */
const SHOWS_ITS_CORPUS = ["/", "/search", "/ambient"];

/**
 * Open another corpus: what a pick in the corpus menu and in Ctrl+K does.
 * It only writes the URL (#33).
 *
 * On a page about documents only `?kb=` changes and the page stays. An open
 * document or list belongs to the old corpus, and Memory and the Worklog pages
 * are about no corpus at all, so from there it goes to the Library.
 *
 * `go` is for a row that promises to go there ("Go to corpus NAME"): on a page
 * that shows no corpus (Terminals, Settings, Inbox) a changed `?kb=` alone would
 * look as if nothing happened, so it opens the Library as well.
 */
export function useSwitchCorpus(): (name: string, opts?: { go?: boolean }) => void {
  const { pathname } = useLocation();
  const { set, navigate } = useUrl();
  return useCallback(
    (name: string, opts?: { go?: boolean }) => {
      const leaves =
        matchPath({ path: "/a/:kb/*" }, pathname) !== null ||
        matchPath({ path: "/lists/:kb/:id" }, pathname) !== null ||
        outsideDocuments(pathname) ||
        (opts?.go === true && !SHOWS_ITS_CORPUS.includes(pathname));
      if (leaves) navigate(`/?kb=${encodeURIComponent(name)}`);
      else set("kb", name);
    },
    [pathname, set, navigate],
  );
}
