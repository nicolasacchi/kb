import { useEffect, useRef } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { coldSeedKb, coldSeedShell, loadHome, loadLastKb, rememberKb } from "../api/prefs";
import { documentCorpora } from "../lib/corpora";
import { useExplicitKb } from "./useActiveKb";
import { useKbs } from "./useKbs";

/**
 * K1 — remember the corpus across visits, and open it again on a bare "/".
 *
 * Only an explicit choice is remembered (the corpus is in the address), never
 * the default a page falls back to: on a bare "/" this effect runs before the
 * one that reads the memory, and would replace it. Only live corpora of
 * documents are written, so a memory or a session never becomes the way back.
 *
 * The read happens ONCE, on a truly cold entry. The tab's own selection stays
 * the URL, so two tabs on different corpora never fight (#33). Checked against
 * the live list so a reconfigured daemon never resurrects a dead corpus (#13),
 * and skipped when it is the default anyway (no spurious ?kb=).
 *
 * W3.M-d rides the SAME one-shot: `Prefs.home` decides only where a truly bare
 * "/" lands (`coldSeedShell`). It defaults to "grid" and the operator must flip
 * it in Settings — the evidence gate for map-home (criterion recorded in
 * api/prefs.ts). Both seeds fold into ONE `navigate`, so a map-home operator who
 * also has a remembered corpus gets `/?kb=…&shell=map` in a single replace.
 */
export function useRememberedCorpus(): void {
  const { pathname, search } = useLocation();
  const navigate = useNavigate();
  const explicitKb = useExplicitKb();
  const { data: kbs } = useKbs();

  useEffect(() => {
    if (!explicitKb || !kbs) return;
    if (documentCorpora(kbs).some((k) => k.name === explicitKb)) rememberKb(explicitKb);
  }, [explicitKb, kbs]);

  const coldSeeded = useRef(false);
  useEffect(() => {
    if (coldSeeded.current) return;
    if (!kbs || kbs.length === 0) return; // wait for the kb list to load
    coldSeeded.current = true; // one-shot for the app's lifetime
    const target = coldSeedKb({
      kbs: documentCorpora(kbs).map((k) => k.name),
      explicitKb,
      pathname,
      search,
      lastKb: loadLastKb(),
    });
    const shell = coldSeedShell({ home: loadHome(), pathname, search });
    if (!target && !shell) return;
    const p = new URLSearchParams();
    if (target) p.set("kb", target);
    if (shell) p.set("shell", shell);
    navigate(`/?${p.toString()}`, { replace: true });
  }, [kbs, explicitKb, pathname, search, navigate]);
}
