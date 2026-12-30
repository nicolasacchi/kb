// The needs-you notice of the open terminal stands beside the panel, so a panel that covers the window
// silences it (`coverPage.ts`). While it is covered the panel's own polite region says the ask instead: the
// same session as the notice (the shell's verified binding, not while snoozed), from the live row alone. An
// ask that was there before the cover has been said by the notice and is not said again.

import { useEffect, useRef, type Dispatch, type SetStateAction } from "react";
import { useSnoozedRows } from "../../hooks/useSnoozedRows";
import type { LiveStatusRow } from "../../api/sessions";
import { useTermRail } from "../rail/context";
import { UNSURE_WORDS } from "./askFacts";
import { deriveNeeds, firstLine } from "./needsYou";

/** Says a new ask through `say` (the setter of the region's text) while `covered`, and takes it back when it is over. */
export function useCoveredNeeds(covered: boolean, rows: readonly LiveStatusRow[], say: Dispatch<SetStateAction<string>>): void {
  const { sid, presumed } = useTermRail();
  const { attentionRows } = useSnoozedRows(rows);
  const needs = sid && !presumed ? deriveNeeds(attentionRows.find((r) => r.session_id === sid), undefined) : null;
  const lead = needs?.unsure ? UNSURE_WORDS : "Needs you";
  const line = needs === null ? null : needs.source === "none" ? lead : `${lead}: ${firstLine(needs.text)}`;
  /** The ask that was said, here or by the notice. */
  const heard = useRef<string | null>(null);
  useEffect(() => {
    const before = heard.current;
    heard.current = line;
    if (!covered || line === null) {
      // Only its own sentence: the region also speaks for the connection.
      if (before !== null) say((now) => (now === before ? "" : now));
    } else if (line !== before) say(line);
  }, [covered, line, say]);
}
