import { useState, type ReactNode } from "react";
import { Icon } from "./icons";
import { Sheet, type Detent, type SheetProps } from "./Sheet";
import "./moresheet.css";

// PH2-0A - the shared phone More sheet: a slim, content-sized `Sheet` whose title is the accessible name only,
// holding 48 px rows. A MENU, never a second navigation sheet. It closes through `Sheet`'s `useCloseRequest`
// (Back, CloseWatcher, Escape). The row fields are a superset of the terminal's own sheet rows
// (`testId`, `sub` -> `caption`, `tone` -> `danger`, `checked` -> `pressed`/switch) so that sheet can migrate
// later; it is not touched here.
//
// `ui/` has no router: a row with an `href` is drawn through the caller's `renderLink`, like `StateCard`.

export type MoreRowBase = {
  icon?: ReactNode;
  label: string;
  /** A second, quieter line (a reason, a current value). */
  caption?: string;
  /** Becomes `data-testid`. */
  testId?: string;
  disabled?: boolean;
  /** Destructive verb: drawn in the warn colour. */
  danger?: boolean;
  /** Extra `data-*` attributes (e2e hooks such as `data-kb-viewbar-control`). */
  attrs?: Record<string, string>;
};

/** A plain verb: a button (`onSelect`) or a link (`href`). Closes the sheet after `onSelect` unless `keepOpen`. */
export type MoreActionRow = MoreRowBase & {
  kind?: "action";
  /** A toggled-on verb: `aria-pressed`. */
  pressed?: boolean;
  onSelect?: () => void;
  href?: string;
  keepOpen?: boolean;
};

/** An on/off row (`role="switch"`). The sheet stays open when it is flipped. */
export type MoreSwitchRow = MoreRowBase & {
  kind: "switch";
  checked: boolean;
  onToggle: (next: boolean) => void;
};

/** `-`, the value, `+` in 44 px cells. */
export type MoreStepperRow = MoreRowBase & {
  kind: "stepper";
  value: string;
  onDecrease: () => void;
  onIncrease: () => void;
  decreaseLabel?: string;
  increaseLabel?: string;
  canDecrease?: boolean;
  canIncrease?: boolean;
};

/** A few exclusive options (three fit) in 44 px cells. */
export type MoreSegmentRow = MoreRowBase & {
  kind: "segment";
  options: { value: string; label: string }[];
  value: string;
  onSelect: (value: string) => void;
};

/** A section caption. */
export type MoreHeadingRow = { kind: "heading"; label: string };

/** Anything else (a native select, an input): the caller draws it. */
export type MoreCustomRow = { kind: "custom"; id: string; node: ReactNode };

export type MoreRow =
  | MoreActionRow
  | MoreSwitchRow
  | MoreStepperRow
  | MoreSegmentRow
  | MoreHeadingRow
  | MoreCustomRow;

export type MoreSheetProps = {
  open: boolean;
  onClose: () => void;
  /** The dialog's accessible name (not painted). */
  title: string;
  rows: MoreRow[];
  /** Draw an `href` row through the app's router link; call `onNavigate` from its click so the sheet closes. Default: a plain anchor that does. */
  renderLink?: (href: string, children: ReactNode, className: string, onNavigate: () => void) => ReactNode;
  /** Forwarded to `Sheet`: keep focus on a caller's input (`"none"`) or move it to a ref. */
  initialFocus?: SheetProps["initialFocus"];
  /** Forwarded to `Sheet`: keys a focused child input already handles. */
  ignoreEscape?: SheetProps["ignoreEscape"];
  id?: string;
};

function Body({ row }: { row: MoreRowBase }) {
  return (
    <>
      {row.icon ? (
        <span className="kb-more__ico" aria-hidden="true">
          {row.icon}
        </span>
      ) : null}
      <span className="kb-more__txt">
        <span className="kb-more__label">{row.label}</span>
        {row.caption ? <span className="kb-more__caption">{row.caption}</span> : null}
      </span>
    </>
  );
}

const cls = (row: MoreRowBase, extra = ""): string =>
  `kb-more__row${extra}${row.danger ? " kb-more__row--danger" : ""}`;

const tid = (row: MoreRowBase): Record<string, string> => ({
  ...(row.testId ? { "data-testid": row.testId } : {}),
  ...(row.attrs ?? {}),
});

function RowView({
  row,
  close,
  renderLink,
}: {
  row: MoreRow;
  close: () => void;
  renderLink: NonNullable<MoreSheetProps["renderLink"]>;
}) {
  // An `href` row closes the sheet when followed (and runs `onSelect` first), unless `keepOpen`: a router link in a
  // persistent host would otherwise leave the modal open over the new route.
  if ("kind" in row && row.kind === "heading") return <div className="kb-more__heading">{row.label}</div>;
  if ("kind" in row && row.kind === "custom") return <div className="kb-more__custom">{row.node}</div>;
  if ("kind" in row && row.kind === "switch") {
    return (
      <button
        type="button"
        role="switch"
        aria-checked={row.checked}
        className={cls(row)}
        disabled={row.disabled}
        {...tid(row)}
        onClick={() => row.onToggle(!row.checked)}
      >
        <Body row={row} />
        <span className="kb-more__track" aria-hidden="true" data-on={row.checked ? "" : undefined} />
      </button>
    );
  }
  if ("kind" in row && row.kind === "stepper") {
    const dec = row.decreaseLabel ?? `${row.label}: decrease`;
    const inc = row.increaseLabel ?? `${row.label}: increase`;
    return (
      <div className={cls(row, " kb-more__row--stepper")} role="group" aria-label={row.label} {...tid(row)}>
        <Body row={row} />
        <span className="kb-more__cells">
          <button
            type="button"
            className="kb-more__cell"
            aria-label={dec}
            disabled={row.disabled || row.canDecrease === false}
            onClick={row.onDecrease}
          >
            <Icon.Minus aria-hidden="true" />
          </button>
          <output className="kb-more__value">{row.value}</output>
          <button
            type="button"
            className="kb-more__cell"
            aria-label={inc}
            disabled={row.disabled || row.canIncrease === false}
            onClick={row.onIncrease}
          >
            <Icon.Plus aria-hidden="true" />
          </button>
        </span>
      </div>
    );
  }
  if ("kind" in row && row.kind === "segment") {
    return (
      <div className={cls(row, " kb-more__row--segment")}>
        <Body row={row} />
        <div role="group" aria-label={row.label} className="kb-more__segment" {...tid(row)}>
          {row.options.map((o) => (
            <button
              key={o.value}
              type="button"
              className="kb-more__cell kb-more__cell--text"
              aria-pressed={row.value === o.value}
              disabled={row.disabled}
              onClick={() => row.onSelect(o.value)}
            >
              {o.label}
            </button>
          ))}
        </div>
      </div>
    );
  }
  const a = row as MoreActionRow;
  if (a.href !== undefined && !a.disabled) {
    return (
      <>
        {renderLink(
          a.href,
          <Body row={a} />,
          cls(a),
          () => {
            a.onSelect?.();
            if (!a.keepOpen) close();
          },
        )}
      </>
    );
  }
  return (
    <button
      type="button"
      className={cls(a)}
      aria-pressed={a.pressed}
      disabled={a.disabled}
      {...tid(a)}
      onClick={() => {
        a.onSelect?.();
        if (!a.keepOpen) close();
      }}
    >
      <Body row={a} />
    </button>
  );
}

const defaultLink = (href: string, children: ReactNode, className: string, onNavigate: () => void): ReactNode => (
  <a href={href} className={className} onClick={onNavigate}>
    {children}
  </a>
);

export function MoreSheet({ open, onClose, title, rows, renderLink, initialFocus, ignoreEscape, id }: MoreSheetProps) {
  // A content-sized menu never uses the full detent, but `Sheet` is a controlled detent machine.
  const [detent, setDetent] = useState<Detent>("peek");
  const opt: Partial<SheetProps> = {};
  if (initialFocus !== undefined) opt.initialFocus = initialFocus;
  if (ignoreEscape !== undefined) opt.ignoreEscape = ignoreEscape;
  if (id !== undefined) opt.id = id;
  return (
    <Sheet
      open={open}
      detent={detent}
      onDetentChange={setDetent}
      onClose={onClose}
      title={title}
      titleHidden
      slim
      peek="fit"
      full="92dvh"
      {...opt}
    >
      <div className="kb-more" role="group" aria-label={title}>
        {rows.map((row, i) => (
          <RowView
            key={"id" in row ? row.id : `${i}-${"label" in row ? row.label : ""}`}
            row={row}
            close={onClose}
            renderLink={renderLink ?? defaultLink}
          />
        ))}
      </div>
    </Sheet>
  );
}
