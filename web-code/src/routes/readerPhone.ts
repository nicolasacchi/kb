import type { ReactNode } from "react";
import type { MoreRow } from "@kb/ui/MoreSheet";

// PH2CREADA — the phone reader's pure plans. Reader.tsx renders from these so the
// row set, its order and the pane-header composition are pinned by plain vitest
// (web-code has no component test runner). Nothing here reads the DOM or React state.

/// The pane-header items, in render order. `toolbar` is the desktop ViewBar
/// cluster (pane 1 only); the phone replaces it with `comments` + `more`.
export type PaneHeaderItem =
  | "burger"
  | "history-back"
  | "history-forward"
  | "basename"
  | "provisional"
  | "toolbar"
  | "comments"
  | "more"
  | "tools"
  | "close";

export interface PaneHeaderPlan {
  /// Render the old `.kbc-reader__top` row (burger, scope portal, tools toggle).
  /// False only on a phone whose pane carries its own header.
  topRow: boolean;
  /// Hide the in-pane `RefPicker` (the Spine `RefChip` is the one ref control).
  hideRefPicker: boolean;
  /// What the pane's `PaneChrome` row holds, in order. Empty: no pane header at all.
  items: PaneHeaderItem[];
}

/// `toolbarInPane` is false for diff, story and sentinel views: they have no pane
/// header, so they keep the old header row on every viewport.
export function paneHeaderPlan(isMobile: boolean, pane: 1 | 2, toolbarInPane: boolean): PaneHeaderPlan {
  if (!toolbarInPane) return { topRow: true, hideRefPicker: false, items: [] };
  if (!isMobile) {
    return {
      topRow: true,
      hideRefPicker: false,
      items: ["history-back", "history-forward", "basename", "provisional", ...(pane === 1 ? (["toolbar"] as const) : [])],
    };
  }
  if (pane === 2) {
    return { topRow: false, hideRefPicker: true, items: ["history-back", "basename", "provisional", "close"] };
  }
  return {
    topRow: false,
    hideRefPicker: true,
    items: ["burger", "history-back", "history-forward", "basename", "provisional", "comments", "more", "tools"],
  };
}

export type ProvenanceChoice = "off" | "dots" | "age";

export interface ReaderMoreState {
  codeFontSize: number;
  fontSizeMin: number;
  fontSizeMax: number;
  provenanceMode: ProvenanceChoice;
  wrap: boolean;
  paramHints: boolean;
  lenses: boolean;
  sticky: boolean;
}

export interface ReaderMoreActions {
  setFontSize(next: number): void;
  setProvenance(next: ProvenanceChoice): void;
  setWrap(next: boolean): void;
  setParamHints(next: boolean): void;
  setLenses(next: boolean): void;
  setSticky(next: boolean): void;
}

export interface ReaderMoreSlots {
  /// Icons come from the shared registry (`ui/src/iconVerbs.ts`); the caller draws them.
  provenanceIcon?: ReactNode;
  wrapIcon?: ReactNode;
  /// The Add to set row (a custom row: it carries its own popover). Absent: no row.
  addToSet?: ReactNode | null;
}

/// The More sheet's rows: text size, provenance, wrap, parameter hints, code
/// lenses, sticky scope, Add to set. Switches stay open when flipped.
export function readerMoreRows(
  state: ReaderMoreState,
  actions: ReaderMoreActions,
  slots: ReaderMoreSlots = {},
): MoreRow[] {
  const rows: MoreRow[] = [
    {
      kind: "stepper",
      label: "Text size",
      value: `${state.codeFontSize} px`,
      decreaseLabel: "Decrease code font size",
      increaseLabel: "Increase code font size",
      canDecrease: state.codeFontSize > state.fontSizeMin,
      canIncrease: state.codeFontSize < state.fontSizeMax,
      onDecrease: () => actions.setFontSize(state.codeFontSize - 1),
      onIncrease: () => actions.setFontSize(state.codeFontSize + 1),
      attrs: { "data-kbc-fontsize-stepper": "" },
    },
    {
      kind: "segment",
      label: "Provenance",
      ...(slots.provenanceIcon ? { icon: slots.provenanceIcon } : {}),
      options: [
        { value: "off", label: "Off" },
        { value: "dots", label: "Dots" },
        { value: "age", label: "Age" },
      ],
      value: state.provenanceMode,
      onSelect: (v) => actions.setProvenance(v as ProvenanceChoice),
      attrs: { "data-kbc-provenance-mode": state.provenanceMode },
    },
    {
      kind: "switch",
      label: "Wrap lines",
      ...(slots.wrapIcon ? { icon: slots.wrapIcon } : {}),
      checked: state.wrap,
      onToggle: actions.setWrap,
      attrs: { "data-kbc-wrap-toggle": "" },
    },
    {
      kind: "switch",
      label: "Parameter hints",
      checked: state.paramHints,
      onToggle: actions.setParamHints,
      attrs: { "data-kbc-param-hints-toggle": "" },
    },
    {
      kind: "switch",
      label: "Code lenses",
      checked: state.lenses,
      onToggle: actions.setLenses,
      attrs: { "data-kbc-lenses-toggle": "" },
    },
    {
      kind: "switch",
      label: "Sticky scope",
      checked: state.sticky,
      onToggle: actions.setSticky,
      attrs: { "data-kbc-sticky-toggle": "" },
    },
  ];
  if (slots.addToSet) rows.push({ kind: "custom", id: "add-to-set", node: slots.addToSet });
  return rows;
}
