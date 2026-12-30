import { useLocation } from "react-router-dom";
import { loadLastKb } from "../api/prefs";
import type { KbSummary } from "../api/client";
import { defaultKb, documentCorpora, isDocumentKb, outsideDocuments } from "../lib/corpora";
import { getLastGalleryUrl } from "../lib/lastGalleryUrl";
import { useExplicitKb } from "./useActiveKb";
import { useKbs } from "./useKbs";

/** The document corpus used last: this tab's last gallery, else the remembered one. Null when neither still holds documents. */
function lastDocumentKb(kbs: readonly KbSummary[] | undefined): string | null {
  if (!kbs) return null;
  const docs = new Set(documentCorpora(kbs).map((k) => k.name));
  const seen = getLastGalleryUrl()?.kb;
  if (seen && docs.has(seen)) return seen;
  const remembered = loadLastKb();
  return remembered && docs.has(remembered) ? remembered : null;
}

/**
 * The corpus a door or a link carries. The one in the address when it holds
 * documents. On a memory or a session (or on their pages, which name no corpus)
 * the document corpus used last, so that Library and Search lead back to
 * documents. Null on any other page that names none, and also when the way back
 * is the default corpus, which a link without a corpus opens anyway: those links
 * stay clean, and a bare `/sessions` keeps opening the view it remembers.
 *
 * It BUILDS explicit links and never selects: the active kb is still a pure
 * function of the address (#33).
 */
export function useNavKb(): string | null {
  const explicit = useExplicitKb();
  const { pathname } = useLocation();
  const { data: kbs } = useKbs();
  if (explicit && isDocumentKb(explicit, kbs)) return explicit;
  if (!explicit && !outsideDocuments(pathname)) return null;
  const last = lastDocumentKb(kbs);
  return last === defaultKb(kbs) ? null : last;
}

/** Always a place where documents live (null only before the list has loaded): the first choice of every "save in" list. */
export function useDocumentKb(): string | null {
  const nav = useNavKb();
  const { data: kbs } = useKbs();
  return nav ?? defaultKb(kbs);
}
