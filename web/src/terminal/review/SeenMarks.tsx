// Mounted once at the app root, beside the notifier. The notifier takes a terminal's "finished" mark back when the
// terminal was in sight. A turn that was read or answered on the To review page was looked at too, but the notifier
// does not hear of it: this takes the mark back then, and with it the number in the tab's title and on the app's
// badge. What counts as looked at is the hub's own (`settleMarks`). Shows nothing, and reads nothing before there
// is a mark, which only a caller the terminal tier admits ever has.

import { useEffect, useState } from "react";
import { setExtraAttention } from "../../hooks/useDocumentTitle";
import { useSwitchRows } from "../hub/useSwitchRows";
import { useLookedMarks } from "../looked";
import { peekMarks, setMarks, useTermAttention, type TermMarks } from "../notify/attention";
import { finishedUnseenCount } from "../notify/attentionCount";
import { settleMarks } from "./reviewModel";

export function SeenMarks() {
  const marks = useTermAttention();
  const [seen] = useState(() => new Map<string, number>());
  const wanted = seen.size > 0 || Object.values(marks).some((m) => m.finishedUnseen);
  return wanted ? <Settle marks={marks} seen={seen} /> : null;
}

function Settle({ marks, seen }: { marks: TermMarks; seen: Map<string, number> }): null {
  const rows = useSwitchRows();
  const looks = useLookedMarks();
  useEffect(() => {
    // The marks as they are now: the notifier may have written them in this very pass.
    const next = settleMarks(peekMarks(), seen, rows, looks);
    if (next === null) return;
    setMarks(next);
    setExtraAttention(finishedUnseenCount(next));
  }, [marks, seen, rows, looks]);
  return null;
}
