// The way from a file of the terminal's folder to kb-code: there only when a corpus declares the folder, or the main
// folder of its repository. Of a copy kb-code knows the branch, not what is not committed there.

import { useMemo } from "react";
import { useKbs } from "../../hooks/useKbs";
import { codeReaderUrl } from "../../lib/codeLensUrl";
import { useCopies } from "../changesview/copies";
import { declaredRepo } from "../convview/codeReaderRoots";
import { useTermRail } from "../rail/context";

export interface CodeDoor {
  /** `path` is below the terminal's folder; "" is the folder itself. */
  href: (path: string) => string;
  /** What to know before it is opened; null when it shows the folder as it is. */
  note: string | null;
}

export function useCodeDoor(on: boolean): CodeDoor | null {
  const { termId, cwd } = useTermRail();
  const kbs = useKbs({ enabled: on }).data;
  const own = useMemo(() => declaredRepo(kbs, [cwd]), [kbs, cwd]);
  const any = kbs?.some((k) => k.code_url !== null) === true;
  const copies = useCopies(termId, on && own === null && any).data;
  return useMemo(() => {
    if (own !== null) return { href: (path) => codeReaderUrl(own.codeUrl, own.repo, path), note: null };
    const here = copies?.copies.find((c) => c.own);
    if (here === undefined) return null;
    const to = declaredRepo(kbs, [here.folder, copies?.copies.find((c) => c.main)?.folder]);
    if (to === null || (!here.main && here.branch === null)) return null;
    const sub = copies?.sub === undefined ? "" : `${copies.sub}/`;
    return here.main
      ? { href: (path) => codeReaderUrl(to.codeUrl, to.repo, `${sub}${path}`), note: null }
      : { href: (path) => codeReaderUrl(to.codeUrl, to.repo, `${sub}${path}`, null, here.branch ?? undefined), note: "without what is not committed" };
  }, [own, copies, kbs]);
}
