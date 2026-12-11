// OL TIME2 — the caption strip on a HISTORICAL render (`?at=<unix>`).
//
// The daemon serves the artifact body as it stood; this strip is the honest
// label for that: which moment was asked for, which version answered it
// (nearest earlier, unless the second matched), and the sibling caveat. It
// also owns the two exits: "then | now" (a split holding the SAME artifact at
// its working version in the second pane) and "back to today".
//
// It renders only while `?at=` is present, so the default reader is
// byte-identical. The resolution is the SPA mirror of the daemon's
// (`lib/memento.ts`) over the `["versions", kb, id]` timeline the rail
// already holds; no extra fetch.

import { useMemo, useState } from "react";
import { Icon } from "@kb/ui/icons";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import { Notice } from "@kb/ui/Notice";
import { useIsMobile } from "../../hooks/useIsMobile";
import { useVersions } from "../../hooks/useVersions";
import { resolveMemento, type Memento } from "../../lib/memento";
import { asOfCaption, fmtLocalTs } from "../../lib/asOf";

export function AsOfBarView({
  memento,
  loading,
  split,
  onSplit,
  onToday,
}: {
  memento: Memento | null;
  loading: boolean;
  /** "open" = offer then|now; "close" = the split is open, offer to close it. */
  split?: "open" | "close";
  onSplit?: () => void;
  onToday: () => void;
}) {
  const miss = memento !== null && memento.version === null;
  // PH2-BAR - phone: one 44 px row (caption + chevron) opening a slim sheet
  // that holds the two exits.
  const isMobile = useIsMobile();
  const [sheetOpen, setSheetOpen] = useState(false);
  const caption = memento
    ? asOfCaption(memento, fmtLocalTs)
    : loading
      ? "opening an earlier version…"
      : "this artifact has no recorded versions";
  if (isMobile) {
    const rows: MoreRow[] = [];
    if (split && onSplit)
      rows.push({
        label: split === "open" ? "then | now" : "close split",
        icon: <Icon.Table aria-hidden="true" />,
        testId: "asof-split",
        onSelect: onSplit,
      });
    rows.push({
      label: "back to today",
      icon: <Icon.ArrowLeft aria-hidden="true" />,
      testId: "asof-today",
      onSelect: onToday,
    });
    return (
      <div
        className={`asof-bar asof-bar--phone${miss ? " asof-bar--miss" : ""}`}
        role="status"
        data-testid="asof-bar"
      >
        <button
          type="button"
          className="asof-bar__row"
          aria-haspopup="dialog"
          aria-expanded={sheetOpen}
          onClick={() => setSheetOpen(true)}
        >
          <span className="asof-bar__msg" data-testid="asof-caption">
            {caption}
          </span>
          <Icon.Chevron aria-hidden="true" />
        </button>
        <MoreSheet
          open={sheetOpen}
          onClose={() => setSheetOpen(false)}
          title="earlier version"
          rows={rows}
        />
      </div>
    );
  }
  // DK-READER: the desktop strip is a `Notice` (info tone: role=status, a miss
  // stays muted via `asof-bar--miss`, never an alert). `.asof-bar*` and the
  // testids are unchanged.
  return (
    <Notice
      tone="info"
      className={`asof-bar${miss ? " asof-bar--miss" : ""}`}
      attrs={{ "data-testid": "asof-bar" }}
      actions={
        <span className="asof-bar__acts">
          {split && onSplit && (
            <button
              type="button"
              className="asof-bar__btn"
              data-testid="asof-split"
              onClick={onSplit}
              title={
                split === "open"
                  ? "show this moment beside the current file"
                  : "close the then | now split"
              }
            >
              {split === "open" ? "then | now" : "close split"}
            </button>
          )}
          <button
            type="button"
            className="asof-bar__btn"
            data-testid="asof-today"
            onClick={onToday}
          >
            back to today
          </button>
        </span>
      }
    >
      <span className="asof-bar__msg" data-testid="asof-caption">
        {caption}
      </span>
    </Notice>
  );
}

export default function AsOfBar({
  kb,
  id,
  at,
  split,
  onSplit,
  onToday,
}: {
  kb: string;
  id: string;
  at: number;
  split?: "open" | "close";
  onSplit?: () => void;
  onToday: () => void;
}) {
  const { versions, loading, error } = useVersions(kb, id, true);
  const memento = useMemo(
    () => (loading || error ? null : resolveMemento(versions, at)),
    [versions, at, loading, error],
  );
  return (
    <AsOfBarView
      memento={memento}
      loading={loading}
      split={split}
      onSplit={onSplit}
      onToday={onToday}
    />
  );
}
