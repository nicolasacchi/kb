import { useState, type ComponentType, type CSSProperties } from "react";
import { IconBtn, iconBtnClass } from "@kb/ui/IconBtn";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import type { ReviewPatchset } from "../../api/types";
import { useIsMobile } from "../../hooks/useIsMobile";
import { Icon } from "../iconSet";
import { formatUnixSeconds, relativeTime, shortSha } from "../../lib/format";
import { PS_CHIPS_MAX, patchsetChips } from "./roomDesk";
import { patchsetBaseShort, patchsetKindLabel, patchsetKindSpec } from "../../lib/reviewBase";

export interface PatchsetStripProps {
  patchsets: ReviewPatchset[];
  compareMode: boolean;
  fromPs: number | null;
  toPs: number | null;
  activePsNum: number | null;
  interdiffFrom: number | undefined;
  interdiffTo: number | undefined;
  onSelectPs: (n: number) => void;
  onComparePick: (n: number) => void;
  onToggleCompare: () => void;
  /// v0.44 F9 — "ps4 · rebase-only since your verdict (0 author changes)",
  /// from `GET /api/reviews/{id}/since` (`lib/reviewSince.ts`). Absent when
  /// there is no verdict or no later patchset.
  sinceLabel?: string | null;
}

export default function PatchsetStrip({
  patchsets,
  compareMode,
  fromPs,
  toPs,
  activePsNum,
  interdiffFrom,
  interdiffTo,
  onSelectPs,
  onComparePick,
  onToggleCompare,
  sinceLabel,
}: PatchsetStripProps) {
  const isMobile = useIsMobile();
  const [open, setOpen] = useState(false);
  if (isMobile) {
    // PH2CREVROOM - one chip ("ps3" + a chevron) opens a sheet listing the patchsets; the existing Compare
    // control stays in the strip as it is today. In compare mode the sheet stays open for the two picks.
    const active = patchsets.find((p) => p.ps_number === activePsNum) ?? patchsets[patchsets.length - 1];
    const rows: MoreRow[] = [...patchsets].reverse().map((p) => {
      const kindLabel = patchsetKindLabel(p.kind);
      const picked =
        compareMode ? fromPs === p.ps_number || toPs === p.ps_number : activePsNum === p.ps_number;
      return {
        label: `ps${p.ps_number}${kindLabel ? ` · ${kindLabel}` : ""}`,
        caption: `${relativeTime(p.captured_at)} · ${shortSha(p.tip_sha_full || p.tip_sha)} · base ${patchsetBaseShort(p)}`,
        pressed: picked,
        keepOpen: compareMode,
        attrs: { "data-kbc-review-ps": String(p.ps_number) },
        onSelect: () => (compareMode ? onComparePick(p.ps_number) : onSelectPs(p.ps_number)),
      };
    });
    return (
      <>
        <div className="kbc-review__ps-strip kbc-review__ps-strip--phone" data-kbc-review-ps-strip role="toolbar" aria-label="patchsets">
          {active && (
            <button
              type="button"
              className="kbc-review__ps-chip kbc-review__ps-chip--active"
              aria-haspopup="dialog"
              aria-label={`patchset ps${active.ps_number}, change patchset`}
              onClick={() => setOpen(true)}
              data-kbc-review-ps-chip
            >
              ps{active.ps_number}
              <Icon.ChevDown aria-hidden="true" />
            </button>
          )}
          <button
            type="button"
            className={"kbc-review__compare-toggle" + (compareMode ? " kbc-review__compare-toggle--on" : "")}
            onClick={() => {
              onToggleCompare();
              if (!compareMode) setOpen(true);
            }}
            data-kbc-review-compare
          >
            {compareMode ? "Comparing…" : "Compare two"}
          </button>
        </div>
        {sinceLabel && (
          <p className="kbc-review__since" data-kbc-review-since>
            {sinceLabel}
          </p>
        )}
        {compareMode && (
          <p className="kbc-review__compare-hint" data-kbc-review-compare-hint>
            {fromPs == null
              ? "Pick the FROM patchset chip."
              : toPs == null
                ? `FROM ps${fromPs} — pick the TO patchset chip.`
                : `Interdiff ps${interdiffFrom} → ps${interdiffTo}.`}
          </p>
        )}
        <MoreSheet open={open} onClose={() => setOpen(false)} title="Patchsets" rows={rows} />
      </>
    );
  }
  // DK-CODEREV-A - desktop: compact chips ("ps3" plus a kind glyph; age, sha and base in the title), the last
  // three shown and the rest in one menu; Compare is an icon button. The "since" line and the compare hint are
  // `PatchsetNotes`, rendered by the Room under the tab row.
  const { shown, overflow } = patchsetChips(patchsets, PS_CHIPS_MAX, activePsNum, compareMode);
  const titleOf = (p: ReviewPatchset): string => {
    const kindLabel = patchsetKindLabel(p.kind);
    return `ps${p.ps_number} · ${formatUnixSeconds(p.captured_at)} · ${shortSha(p.tip_sha_full || p.tip_sha)}${
      kindLabel ? ` · ${kindLabel}` : ""
    } · base ${patchsetBaseShort(p)}`;
  };
  const overflowItems: MenuItem[] = overflow.map((p) => ({
    id: `ps${p.ps_number}`,
    label: `ps${p.ps_number}${patchsetKindLabel(p.kind) ? ` · ${patchsetKindLabel(p.kind)}` : ""} · ${relativeTime(p.captured_at)}`,
    attrs: { "data-kbc-review-ps": String(p.ps_number) },
    onSelect: () => onSelectPs(p.ps_number),
  }));
  return (
    <div className="kbc-review__ps-strip kbc-review__ps-strip--desk" data-kbc-review-ps-strip role="toolbar" aria-label="patchsets">
      {overflowItems.length > 0 && (
        <Menu
          trigger={{
            className: iconBtnClass({ look: true, className: "kbc-review__tool" }),
            label: "Earlier patchsets",
            icon: <Icon.History />,
            badge: overflowItems.length,
            attrs: { "data-kbc-review-ps-more": "" },
          }}
          items={overflowItems}
        />
      )}
      {shown.map((p) => {
        const isActive = !compareMode && activePsNum === p.ps_number;
        const isFrom = compareMode && fromPs === p.ps_number;
        const isTo = compareMode && toPs === p.ps_number;
        const kindSpec = patchsetKindSpec(p.kind);
        const KindGlyph = (Icon as Record<string, ComponentType<{ "aria-hidden"?: boolean }> | undefined>)[kindSpec.icon];
        const kindStyle: CSSProperties = { ["--kbc-ps-kind-color" as string]: `var(${kindSpec.token})` };
        return (
          <button
            key={p.ps_number}
            type="button"
            className={
              "kbc-review__ps-chip" +
              (isActive ? " kbc-review__ps-chip--active" : "") +
              (isFrom ? " kbc-review__ps-chip--from" : "") +
              (isTo ? " kbc-review__ps-chip--to" : "")
            }
            title={titleOf(p)}
            aria-pressed={isActive || isFrom || isTo}
            onClick={() => (compareMode ? onComparePick(p.ps_number) : onSelectPs(p.ps_number))}
            data-kbc-review-ps={p.ps_number}
          >
            ps{p.ps_number}
            {p.kind && KindGlyph && kindSpec.icon !== "Dot" && (
              <span className="kbc-review__ps-kind" style={kindStyle} data-kbc-review-ps-kind={p.kind}>
                <KindGlyph aria-hidden={true} />
              </span>
            )}
          </button>
        );
      })}
      <IconBtn
        className={iconBtnClass({ look: true, className: "kbc-review__tool kbc-review__compare-toggle" })}
        label="Compare two patchsets"
        titleText={compareMode ? "Comparing — pick two patchsets (press again to leave)" : "Compare two patchsets"}
        icon={<Icon.Swap />}
        aria-pressed={compareMode}
        onClick={onToggleCompare}
        attrs={{ "data-kbc-review-compare": "" }}
      />
    </div>
  );
}

export interface PatchsetNotesProps {
  compareMode: boolean;
  fromPs: number | null;
  toPs: number | null;
  interdiffFrom: number | undefined;
  interdiffTo: number | undefined;
  sinceLabel?: string | null;
}

/// The "since your verdict" line and the compare hint, under the Room's tab row (desktop).
export function PatchsetNotes({ compareMode, fromPs, toPs, interdiffFrom, interdiffTo, sinceLabel }: PatchsetNotesProps) {
  return (
    <>
      {sinceLabel && (
        <p className="kbc-review__since" data-kbc-review-since>
          {sinceLabel}
        </p>
      )}
      {compareMode && (
        <p className="kbc-review__compare-hint" data-kbc-review-compare-hint>
          {fromPs == null
            ? "Pick the FROM patchset chip."
            : toPs == null
              ? `FROM ps${fromPs} — pick the TO patchset chip.`
              : `Interdiff ps${interdiffFrom} → ps${interdiffTo}.`}
        </p>
      )}
    </>
  );
}
