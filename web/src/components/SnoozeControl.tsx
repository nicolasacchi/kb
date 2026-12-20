// SNOOZE - the one control that snoozes (and unsnoozes) a waiting or blocked session. Mounted on a Now band row
// and on the session page. Browser-local attention state: it only quiets the attention surfaces (chip, badge,
// banner, toasts); the session stays in every list. A row that is not waiting on the operator shows nothing.

import { useMemo } from "react";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import type { MoreRow } from "@kb/ui/MoreSheet";
import { useLiveSessions } from "../hooks/useLiveSessions";
import { useSnoozedRows } from "../hooks/useSnoozedRows";
import { rowName } from "../lib/liveRowWire";
import { canSnooze, makeSnooze, SNOOZE_PRESETS, snoozeLabel } from "../lib/snooze";
import { addSnooze, removeSnooze } from "../lib/snoozeStore";
import type { LiveStatusRow } from "../api/sessions";

export default function SnoozeControl({ row }: { row: LiveStatusRow }) {
  const one = useMemo(() => [row], [row]);
  const { snoozed } = useSnoozedRows(one);
  const entry = snoozed.get(row.session_id);
  const name = rowName(row).text;

  if (entry) {
    return (
      <span className="kb-nowf__snoozebox">
        <span
          className="kb-nowf__chip kb-nowf__chip--snoozed"
          data-testid="nowf-snoozed"
          title="Quiet in the header, badges and notifications until then; it stays in every list"
        >
          {snoozeLabel(entry, Date.now())}
        </span>
        <button
          type="button"
          className="kb-nowf__snooze"
          data-testid="nowf-unsnooze"
          aria-label={`Unsnooze ${name}`}
          onClick={() => removeSnooze(row.session_id)}
        >
          Unsnooze
        </button>
      </span>
    );
  }
  if (!canSnooze(row)) return null;

  const items: MenuItem[] = SNOOZE_PRESETS.map((p) => ({
    id: p.id,
    label: p.label,
    attrs: { "data-testid": `nowf-snooze-${p.id}` },
    onSelect: () => addSnooze(makeSnooze(row, p.id, Date.now())),
  }));
  return (
    <span className="kb-nowf__snoozebox">
      <Menu
        fixed
        surfaceLabel={`Snooze ${name} for`}
        items={items}
        trigger={({ toggle, ref, aria, triggerId }) => (
          <button
            ref={ref}
            id={triggerId}
            type="button"
            className="kb-nowf__snooze"
            data-testid="nowf-snooze"
            aria-label={`Snooze ${name}`}
            {...aria}
            onClick={toggle}
          >
            Snooze
          </button>
        )}
      />
    </span>
  );
}

/** The session page's mount: finds the session's live row in the shared live-status query; nothing without one. */
export function SessionSnooze({ sid }: { sid: string }) {
  const { rows } = useLiveSessions();
  const row = rows.find((r) => r.session_id === sid);
  return row ? <SnoozeControl row={row} /> : null;
}

/**
 * The phone session page's More-sheet rows for the same control: the page's phone header is a capped 44 px title
 * bar, so the choices live in the sheet (closed, no page height) instead of an inline row. Empty when the session
 * has no live row or is not waiting on the operator.
 */
export function useSnoozeMoreRows(sid: string): MoreRow[] {
  const { rows } = useLiveSessions();
  const row = rows.find((r) => r.session_id === sid);
  const one = useMemo(() => (row ? [row] : []), [row]);
  const { snoozed } = useSnoozedRows(one);
  const entry = snoozed.get(sid);
  return useMemo(() => {
    if (!row) return [];
    if (entry) {
      return [
        {
          label: "Unsnooze",
          caption: snoozeLabel(entry, Date.now()),
          testId: "session-unsnooze",
          onSelect: () => removeSnooze(sid),
        },
      ];
    }
    if (!canSnooze(row)) return [];
    return SNOOZE_PRESETS.map((p) => ({
      label: p.id === "change" ? "Snooze until it changes" : `Snooze ${p.label.charAt(0).toLowerCase()}${p.label.slice(1)}`,
      testId: `session-snooze-${p.id}`,
      onSelect: () => addSnooze(makeSnooze(row, p.id, Date.now())),
    }));
  }, [row, entry, sid]);
}
