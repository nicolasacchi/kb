import { useEffect, useId, useRef, useState } from "react";
import type { ReactNode } from "react";
import { IconBtn } from "./IconBtn";
import { MoreSheet, type MoreRow } from "./MoreSheet";
import "./viewbar.css";

export type ControlOption = { value: string; label: string };

export type Control = {
  id: string;
  /** The verb shown on the control. Always comes from the caller's registry row. */
  label: string;
  key?: string;
  kind: "button" | "toggle" | "select" | "segment";
  active?: boolean;
  disabled?: boolean;
  /** Why the control is disabled; rendered as a visible caption, never hidden. */
  reason?: string;
  options?: ControlOption[];
  value?: string;
  onSelect?: (value?: string) => void;
  icon?: ReactNode;
  /** Extra `data-*` attributes spread onto the rendered control (e2e selectors). */
  attrs?: Record<string, string>;
  /** DK-U0a: overrides the bar's `iconOnly` for this control. With an `icon`, only the icon is drawn and the
   *  label stays as `aria-label`, `title` and a visually-hidden span (clip, never `display:none`). */
  iconOnly?: boolean;
  /** DK-U0a: a count drawn after the label (`aria-hidden`, so it adds nothing to the name). The label is then
   *  always in the DOM: `label`, a space, then the badge, so the text reads `Drafts 0`. */
  badge?: number | string;
};

export type Cluster = { label: string; controls: Control[] };

/** An icon button that opens a sheet of the named clusters (`overflow="sheet"`). */
export type ViewBarTrigger = { id: string; icon: ReactNode; label: string; clusters: string[] };

export type ViewBarProps = {
  title?: string;
  /** Accessible name of the toolbar when no visible `title` is wanted (the bar then renders no heading). */
  ariaLabel?: string;
  count?: number | string;
  clusters: Cluster[];
  maxVisible?: number;
  moreLabel?: string;
  /** Replace how a control is drawn in the bar; `node` is the default rendering. */
  renderControl?: (control: Control, node: ReactNode) => ReactNode;
  /** Opt-in: a control with an `icon` shows only the icon (its label stays as `aria-label` and `title`, and a
   *  long press names it). A control without an icon is drawn as usual. */
  iconOnly?: boolean;
  /** Opt-in: an icon trigger in place of the text `moreLabel` (label stays as `aria-label` and `title`). */
  moreIcon?: ReactNode;
  /** Opt-in: `"sheet"` draws the More menu in a `MoreSheet` (48 px rows) instead of the popover. */
  overflow?: "menu" | "sheet";
  /** Opt-in: icon triggers, each opening a sheet of its own subset of clusters. The named clusters leave the
   *  bar (their controls live in the sheet); the rest of the bar and the generic More are unchanged. */
  triggers?: ViewBarTrigger[];
  /** Opt-in: keep each cluster's `<legend>` for assistive tech but do not paint it. */
  hideLegends?: boolean;
  /** DK-U0a: extra content in the lead, after the title and the count. */
  lead?: ReactNode;
};

function Keycap({ k }: { k?: string }) {
  return k ? <kbd className="kb-viewbar__kbd">{k}</kbd> : null;
}

function BarControl({ c, uid, iconOnly }: { c: Control; uid: string; iconOnly?: boolean }) {
  const base = `${uid}-${c.id}`;
  const descId = `${base}-d`;
  const reasonId = `${base}-r`;
  const hasReason = !!(c.disabled && c.reason);
  const described = [c.key ? descId : "", hasReason ? reasonId : ""].filter(Boolean).join(" ") || undefined;
  const title = [c.label, c.key ? `(${c.key})` : "", hasReason ? `- ${c.reason}` : ""].filter(Boolean).join(" ");
  const attrs = c.attrs ?? {};
  const bare = !!(c.iconOnly ?? iconOnly) && c.icon !== undefined && c.icon !== null;
  const hasBadge = c.badge !== undefined && c.badge !== null && c.badge !== "";
  // A hidden label span is emitted only where the label is otherwise absent from the DOM AND the caller asked
  // for it (a per-control `iconOnly`, or a badge to read it with). Bar-level `iconOnly` alone stays span-free.
  const hiddenLabel = bare && (c.iconOnly === true || hasBadge);
  const badge = hasBadge ? (
    <>
      {" "}
      <span className="kb-viewbar__badge" aria-hidden="true">
        {c.badge}
      </span>
    </>
  ) : null;
  let control: ReactNode;
  if (c.kind === "select") {
    control = (
      <label className="kb-viewbar__field">
        {c.icon}
        {bare ? null : <span className="kb-viewbar__field-label">{c.label}</span>}
        {hiddenLabel ? <span className="kb-viewbar__sr">{c.label}</span> : null}
        <select
          className="kb-viewbar__select"
          data-kb-viewbar-control={c.id}
          {...(bare ? { "aria-label": c.label } : {})}
          {...attrs}
          value={c.value ?? ""}
          disabled={c.disabled}
          title={title}
          aria-describedby={described}
          onChange={(e) => c.onSelect?.(e.target.value)}
        >
          {(c.options ?? []).map((o) => (
            <option key={o.value} value={o.value}>
              {o.label}
            </option>
          ))}
        </select>
        {badge}
      </label>
    );
  } else if (c.kind === "segment") {
    const group = (
      <div
        role="group"
        aria-label={c.label}
        className="kb-viewbar__segment"
        data-kb-viewbar-control={c.id}
        {...attrs}
        title={title}
        aria-describedby={described}
      >
        {(c.options ?? []).map((o) => (
          <button
            key={o.value}
            type="button"
            className="kb-viewbar__btn"
            aria-pressed={c.value === o.value}
            disabled={c.disabled}
            onClick={() => c.onSelect?.(o.value)}
          >
            {o.label}
          </button>
        ))}
      </div>
    );
    control = c.icon ? (
      <span className="kb-viewbar__field">
        {c.icon}
        {group}
      </span>
    ) : (
      group
    );
  } else if (bare) {
    control = (
      <IconBtn
        label={c.label}
        titleText={title}
        icon={
          hiddenLabel ? (
            <>
              {c.icon}
              <span className="kb-viewbar__sr">{c.label}</span>
              {badge}
            </>
          ) : (
            c.icon
          )
        }
        className="kb-viewbar__btn kb-viewbar__btn--icon"
        data-kb-viewbar-control={c.id}
        {...attrs}
        aria-pressed={c.kind === "toggle" ? !!c.active : undefined}
        disabled={c.disabled}
        aria-describedby={described}
        onClick={() => c.onSelect?.()}
      />
    );
  } else {
    control = (
      <button
        type="button"
        className="kb-viewbar__btn"
        data-kb-viewbar-control={c.id}
        {...attrs}
        aria-pressed={c.kind === "toggle" ? !!c.active : undefined}
        disabled={c.disabled}
        title={title}
        aria-describedby={described}
        onClick={() => c.onSelect?.()}
      >
        {c.icon}
        <span>{c.label}</span>
        {badge}
      </button>
    );
  }
  return (
    <span className="kb-viewbar__item">
      {control}
      {c.key ? (
        <span id={descId} className="kb-viewbar__sr">
          {c.label} <Keycap k={c.key} />
        </span>
      ) : null}
      {hasReason ? (
        <span id={reasonId} className="kb-viewbar__reason">
          {c.reason}
        </span>
      ) : null}
    </span>
  );
}

type Overflow = { cluster: string; control: Control };

function MenuRows({ o, close }: { o: Overflow; close: () => void }) {
  const c = o.control;
  const cap = <span className="kb-viewbar__menu-cluster">{o.cluster}</span>;
  const attrs = c.attrs ?? {};
  const reason = c.disabled && c.reason ? <span className="kb-viewbar__reason">{c.reason}</span> : null;
  if (c.kind === "select") {
    return (
      <div role="none" className="kb-viewbar__menu-row" {...attrs}>
        {cap}
        <label className="kb-viewbar__menu-label">
          {c.label}
          <select
            className="kb-viewbar__select"
            value={c.value ?? ""}
            disabled={c.disabled}
            onChange={(e) => {
              c.onSelect?.(e.target.value);
              close();
            }}
          >
            {(c.options ?? []).map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
        </label>
        {reason}
      </div>
    );
  }
  if (c.kind === "segment") {
    return (
      <>
        {(c.options ?? []).map((opt) => (
          <button
            key={opt.value}
            type="button"
            role="menuitemcheckbox"
            aria-checked={c.value === opt.value}
            className="kb-viewbar__menu-row"
            disabled={c.disabled}
            {...attrs}
            onClick={() => {
              c.onSelect?.(opt.value);
              close();
            }}
          >
            {cap}
            <span className="kb-viewbar__menu-label">
              {c.label}: {opt.label}
            </span>
          </button>
        ))}
        {reason}
      </>
    );
  }
  const toggle = c.kind === "toggle";
  return (
    <button
      type="button"
      role={toggle ? "menuitemcheckbox" : "menuitem"}
      aria-checked={toggle ? !!c.active : undefined}
      className="kb-viewbar__menu-row"
      disabled={c.disabled}
      {...attrs}
      onClick={() => {
        c.onSelect?.();
        close();
      }}
    >
      {cap}
      <span className="kb-viewbar__menu-label">{c.label}</span>
      <Keycap k={c.key} />
      {reason}
    </button>
  );
}

/** The sheet rows for a list of overflow controls; `data-kb-viewbar-control` stays addressable on each. */
function sheetRows(items: Overflow[], withClusterHeadings: boolean): MoreRow[] {
  const rows: MoreRow[] = [];
  let last = "";
  for (const { cluster, control: c } of items) {
    if (withClusterHeadings && cluster !== last) rows.push({ kind: "heading", label: cluster });
    last = cluster;
    const attrs = { "data-kb-viewbar-control": c.id, ...(c.attrs ?? {}) };
    const caption = c.disabled && c.reason ? c.reason : undefined;
    const common = { label: c.label, attrs, disabled: !!c.disabled, ...(caption ? { caption } : {}) };
    if (c.kind === "select") {
      rows.push({
        kind: "custom",
        id: c.id,
        node: (
          <label className="kb-viewbar__menu-label kb-viewbar__sheet-field">
            {c.icon}
            {c.label}
            <select
              className="kb-viewbar__select"
              {...attrs}
              value={c.value ?? ""}
              disabled={c.disabled}
              onChange={(e) => c.onSelect?.(e.target.value)}
            >
              {(c.options ?? []).map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {opt.label}
                </option>
              ))}
            </select>
          </label>
        ),
      });
    } else if (c.kind === "segment") {
      rows.push({
        kind: "segment",
        ...common,
        ...(c.icon ? { icon: c.icon } : {}),
        options: c.options ?? [],
        value: c.value ?? "",
        onSelect: (v: string) => c.onSelect?.(v),
      });
    } else if (c.kind === "toggle") {
      rows.push({
        kind: "action",
        ...common,
        ...(c.icon ? { icon: c.icon } : {}),
        pressed: !!c.active,
        onSelect: () => c.onSelect?.(),
      });
    } else {
      rows.push({
        kind: "action",
        ...common,
        ...(c.icon ? { icon: c.icon } : {}),
        onSelect: () => c.onSelect?.(),
      });
    }
  }
  return rows;
}

export function ViewBar({
  title,
  ariaLabel,
  count,
  clusters,
  maxVisible = 9,
  moreLabel = "More",
  renderControl,
  iconOnly,
  moreIcon,
  overflow: overflowMode = "menu",
  triggers,
  hideLegends,
  lead,
}: ViewBarProps) {
  const uid = useId();
  const menuId = `${uid}-menu`;
  const [open, setOpen] = useState(false);
  /** Which sheet is open: "more" or a trigger id. */
  const [sheet, setSheet] = useState<string | null>(null);
  const wrapRef = useRef<HTMLSpanElement | null>(null);
  const asSheet = overflowMode === "sheet";

  const inTrigger = new Set((triggers ?? []).flatMap((t) => t.clusters));
  const barClusters = triggers && triggers.length > 0 ? clusters.filter((cl) => !inTrigger.has(cl.label)) : clusters;

  let seen = 0;
  const visible: Cluster[] = [];
  const overflow: Overflow[] = [];
  for (const cl of barClusters) {
    const shown: Control[] = [];
    for (const control of cl.controls) {
      if (seen < maxVisible) shown.push(control);
      else overflow.push({ cluster: cl.label, control });
      seen += 1;
    }
    if (shown.length > 0) visible.push({ label: cl.label, controls: shown });
  }
  const hasOverflow = overflow.length > 0;

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    const onDown = (e: Event) => {
      const el = wrapRef.current;
      if (el && e.target instanceof Node && !el.contains(e.target)) setOpen(false);
    };
    document.addEventListener("keydown", onKey);
    document.addEventListener("pointerdown", onDown);
    return () => {
      document.removeEventListener("keydown", onKey);
      document.removeEventListener("pointerdown", onDown);
    };
  }, [open]);

  const closeSheet = () => setSheet(null);
  const activeTrigger = triggers?.find((t) => t.id === sheet);
  const triggerItems = (t: ViewBarTrigger): Overflow[] =>
    t.clusters.flatMap((label) =>
      (clusters.find((cl) => cl.label === label)?.controls ?? []).map((control) => ({ cluster: label, control })),
    );

  return (
    <div data-kb-viewbar role="toolbar" aria-label={ariaLabel ?? title ?? "View"} className="kb-viewbar">
      <div className="kb-viewbar__lead">
        {title ? <span className="kb-viewbar__title">{title}</span> : null}
        {count !== undefined ? <span className="kb-viewbar__count">{count}</span> : null}
        {lead}
      </div>
      <div className="kb-viewbar__clusters">
        {visible.map((cl) => (
          <fieldset key={cl.label} data-kb-viewbar-cluster className="kb-viewbar__cluster">
            <legend className={hideLegends ? "kb-viewbar__legend kb-viewbar__sr" : "kb-viewbar__legend"}>{cl.label}</legend>
            {cl.controls.map((c) => {
              const node = <BarControl c={c} uid={uid} iconOnly={iconOnly} />;
              return <span key={c.id}>{renderControl ? renderControl(c, node) : node}</span>;
            })}
          </fieldset>
        ))}
        {(triggers ?? []).map((t) => (
          <IconBtn
            key={t.id}
            label={t.label}
            icon={t.icon}
            className="kb-viewbar__btn kb-viewbar__btn--icon"
            data-kb-viewbar-trigger={t.id}
            aria-haspopup="dialog"
            aria-expanded={sheet === t.id}
            onClick={() => setSheet(sheet === t.id ? null : t.id)}
          />
        ))}
        {hasOverflow ? (
          <span className="kb-viewbar__more" ref={wrapRef}>
            {moreIcon !== undefined ? (
              <IconBtn
                label={moreLabel}
                icon={moreIcon}
                className="kb-viewbar__btn kb-viewbar__btn--icon"
                data-kb-viewbar-more=""
                aria-haspopup={asSheet ? "dialog" : "menu"}
                aria-expanded={asSheet ? sheet === "more" : open}
                aria-controls={!asSheet && open ? menuId : undefined}
                onClick={() => (asSheet ? setSheet(sheet === "more" ? null : "more") : setOpen((v) => !v))}
              />
            ) : (
              <button
                type="button"
                className="kb-viewbar__btn"
                data-kb-viewbar-more
                aria-haspopup={asSheet ? "dialog" : "menu"}
                aria-expanded={asSheet ? sheet === "more" : open}
                aria-controls={!asSheet && open ? menuId : undefined}
                onClick={() => (asSheet ? setSheet(sheet === "more" ? null : "more") : setOpen((v) => !v))}
              >
                {moreLabel}
              </button>
            )}
            {open && !asSheet ? (
              <div id={menuId} role="menu" aria-label={moreLabel} className="kb-viewbar__menu">
                {overflow.map((o) => (
                  <MenuRows key={o.control.id} o={o} close={() => setOpen(false)} />
                ))}
              </div>
            ) : null}
          </span>
        ) : null}
      </div>
      {asSheet && hasOverflow ? (
        <MoreSheet open={sheet === "more"} onClose={closeSheet} title={moreLabel} rows={sheetRows(overflow, true)} />
      ) : null}
      {activeTrigger ? (
        <MoreSheet
          open
          onClose={closeSheet}
          title={activeTrigger.label}
          rows={sheetRows(triggerItems(activeTrigger), activeTrigger.clusters.length > 1)}
        />
      ) : null}
    </div>
  );
}
