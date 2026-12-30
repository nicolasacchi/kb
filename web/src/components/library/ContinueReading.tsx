import { useEffect, useState } from "react";
import type { BegunDoc } from "../../hooks/useContinueReading";
import { docKey } from "../../lib/dedupeDocs";
import { plainDay } from "../../lib/library";
import DocRow from "./DocRow";

const SHOWN_KEY = "kb:library:continue";

/** How many rows this browser showed last time, or null when it never did. */
export function rememberedRows(): number | null {
  try {
    const n = Number.parseInt(localStorage.getItem(SHOWN_KEY) ?? "", 10);
    return Number.isInteger(n) && n >= 0 && n <= 3 ? n : null;
  } catch {
    return null;
  }
}

// What you began and did not finish, whatever corpus it is in. Not there at all when there is nothing. While the answer
// is on its way the room of last time is kept, so the folders under it stay where they are.
export default function ContinueReading({
  rows,
  pending,
  late,
  kb,
  nowMs,
  rowHeight,
  phone,
}: {
  rows: BegunDoc[];
  pending: boolean;
  /** The documents did not wait any longer: it stays away this time, and has its room the next. */
  late: boolean;
  /** The corpus on screen: a row says its own only when it is another one. */
  kb: string | null;
  nowMs: number;
  rowHeight: number;
  phone: boolean;
}) {
  const [last] = useState(rememberedRows);
  useEffect(() => {
    if (pending) return;
    try {
      localStorage.setItem(SHOWN_KEY, String(rows.length));
    } catch {
      /* storage unavailable: no room is kept next time */
    }
  }, [pending, rows.length]);

  const room = pending ? (last ?? 0) : rows.length;
  if (room === 0 || late) return null;
  return (
    <section className="kb-lib__group" aria-label="Continue reading" aria-busy={pending} data-testid="continue-reading">
      <h2 className="kb-lib__group-name">Continue reading</h2>
      <div className="kb-lib__rows" role="list" style={{ minHeight: room * rowHeight }}>
        {rows.map((h) => (
          <div key={docKey(h.kb, h.id)} className="kb-lib__item" role="listitem">
            <DocRow
              doc={h}
              kb={h.kb}
              corpus={h.kb === kb ? undefined : h.kb}
              since={null}
              nowMs={nowMs}
              when={h.last_opened_unix ? `opened ${plainDay(h.last_opened_unix, nowMs)}` : ""}
              height={rowHeight}
              phone={phone}
            />
          </div>
        ))}
      </div>
    </section>
  );
}
