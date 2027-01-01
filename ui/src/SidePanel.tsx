// The side panel: one frame for the panel beside a page (a terminal, a document, a map). It is a strip of
// tabs of which the open one shows its name, one body in one scroller, a narrow strip while it is closed, and
// the parts a body is made of. Classes that need no component (rows, buttons, fields) are in sidepanel.css.
//
// It only draws: it fetches nothing, holds no timer of its own and remembers nothing. Which tab is open, whether
// the panel is, where that is kept and where the focus goes when one control replaces another is the host's.

import {
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactElement,
  type ReactNode,
  type Ref,
} from "react";
import { createPortal } from "react-dom";
import { Icon } from "./icons";
import { LongPressLabelView, useLongPressLabel, type LongPressBind } from "./useLongPressLabel";
import "./sidepanel.css";

type Attrs = Record<string, string>;

export interface PanelMark {
  tone: "err" | "warn" | "new";
  text: string;
  attrs?: Attrs;
}

export interface PanelTab<Id extends string> {
  id: Id;
  label: string;
  icon: ReactElement;
  /** How many things wait for the reader, or go on now (`badgeTone`). Never how many things there are. */
  badge?: number;
  /** A live count: a hook, called inside the tab's own component. Wins over `badge`. */
  useBadge?: () => number | undefined;
  /** What the count is of, in the tab's name ("Board, 3 pending"). */
  badgeWord?: string;
  /** `ok` for a count of what goes on by itself; default `warn`, for what waits for the reader. */
  badgeTone?: "warn" | "ok";
  badgeAttrs?: Attrs;
  /** A dot, for something that went wrong in this tab, or that came a moment ago and was not seen (`new`). */
  mark?: PanelMark;
  /** A live dot: a hook, called inside the tab's own component. `mark` wins over it. */
  useMark?: () => PanelMark | undefined;
  attrs?: Attrs;
}

const cx = (...names: (string | false | undefined)[]): string => names.filter(Boolean).join(" ");
const NO_BADGE = (): number | undefined => undefined;

/** The count to show; undefined when nothing waits. */
function usePending<Id extends string>(t: PanelTab<Id>): number | undefined {
  const live = (t.useBadge ?? NO_BADGE)();
  const n = t.useBadge ? live : t.badge;
  return n !== undefined && n > 0 ? n : undefined;
}

const NO_MARK = (): PanelMark | undefined => undefined;

/** The tab with the dot it has now. */
function useMarked<Id extends string>(t: PanelTab<Id>): PanelTab<Id> {
  const live = (t.useMark ?? NO_MARK)();
  return t.mark || !live ? t : { ...t, mark: live };
}

/** What follows the label in a tab's name; empty when there is nothing to say. */
const restOfName = <Id extends string>(t: PanelTab<Id>, n: number | undefined): string =>
  `${n !== undefined ? `, ${n} ${t.badgeWord ?? "pending"}` : ""}${t.mark ? `, ${t.mark.text}` : ""}`;

const tipOf = <Id extends string>(t: PanelTab<Id>): string => (t.mark ? `${t.label}, ${t.mark.text}` : t.label);

/** The count and the dot: on the control's corner, or in the line after the open tab's name. */
function Signs<Id extends string>({ t, n, inline = false, drawn = false }: { t: PanelTab<Id>; n: number | undefined; inline?: boolean; drawn?: boolean }): ReactElement {
  return (
    <>
      {n !== undefined ? (
        // `drawn`: the digits come from the style sheet. The long-press label belongs to a control without text.
        <span className={cx("kb-panel__badge", inline && "kb-panel__badge--inline")} aria-label={`${n} ${t.badgeWord ?? "pending"}`} data-tone={t.badgeTone ?? "warn"} data-count={drawn ? n : undefined} {...t.badgeAttrs}>
          {drawn ? null : n}
        </span>
      ) : null}
      {t.mark ? <span className={cx("kb-panel__mark", inline && "kb-panel__mark--inline")} data-tone={t.mark.tone} aria-hidden="true" {...t.mark.attrs} /> : null}
    </>
  );
}

function TabButton<Id extends string>({
  t: tab,
  on,
  idBase,
  press,
  register,
  onSelect,
}: {
  t: PanelTab<Id>;
  on: boolean;
  idBase: string;
  press: LongPressBind | null;
  register: (el: HTMLButtonElement | null) => void;
  onSelect: (id: Id) => void;
}): ReactElement {
  const t = useMarked(tab);
  const n = usePending(t);
  const rest = restOfName(t, n);
  return (
    <button
      type="button"
      role="tab"
      id={`${idBase}-tab-${t.id}`}
      aria-selected={on}
      aria-controls={`${idBase}-panel`}
      tabIndex={on ? 0 : -1}
      className="kb-panel__tab"
      aria-label={rest !== "" ? `${t.label}${rest}` : on ? undefined : t.label}
      title={tipOf(t)}
      ref={register}
      onClick={() => {
        if (!on) onSelect(t.id);
      }}
      {...press}
      {...t.attrs}
    >
      <span className="kb-panel__tab-icon">
        {t.icon}
        {on ? null : <Signs t={t} n={n} drawn={press !== null} />}
      </span>
      {on ? <span className="kb-panel__tab-label">{t.label}</span> : null}
      {on ? <Signs t={t} n={n} inline /> : null}
    </button>
  );
}

/** The strip of tabs. Every tab is an icon, and the open one also says its name, so that they fit side by side. */
export function PanelTabs<Id extends string>({
  tabs,
  active,
  onSelect,
  idBase,
  label,
  end,
  longPress = false,
  tight = false,
  className,
}: {
  tabs: readonly PanelTab<Id>[];
  active: Id;
  onSelect: (id: Id) => void;
  /** The ids of the tabs and of their `PanelBody` are made from it. */
  idBase: string;
  label: string;
  /** A control that is no tab (Shrink): behind a divider, outside the tablist. */
  end?: ReactNode;
  /** A long press on a tab shows its name. */
  longPress?: boolean;
  /** For many tabs with long names: they stand edge to edge, and the open one's count on its corner. */
  tight?: boolean;
  /** On the tablist. */
  className?: string;
}): ReactElement {
  const refs = useRef<Map<Id, HTMLButtonElement>>(new Map());
  const { bind, label: pressed } = useLongPressLabel();
  const current = tabs.find((t) => t.id === active) ?? tabs[0];
  const onKey = (e: KeyboardEvent<HTMLDivElement>): void => {
    // Left/Right/Home/End only (Up/Down stay with the scroller), and only from a tab itself, never with a
    // modifier or from a control inside one.
    if (e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
    if ((e.target as Element).getAttribute?.("role") !== "tab") return;
    const i = tabs.findIndex((t) => t.id === current?.id);
    let n = -1;
    if (e.key === "ArrowRight") n = (i + 1) % tabs.length;
    else if (e.key === "ArrowLeft") n = (i - 1 + tabs.length) % tabs.length;
    else if (e.key === "Home") n = 0;
    else if (e.key === "End") n = tabs.length - 1;
    const next = tabs[n];
    if (!next) return;
    e.preventDefault();
    if (next.id !== current?.id) onSelect(next.id);
    refs.current.get(next.id)?.focus();
  };
  const list = (
    <div className={cx("kb-panel__tabs", className)} role="tablist" aria-orientation="horizontal" aria-label={label} data-tight={tight ? "" : undefined} onKeyDown={onKey}>
      {tabs.map((t) => (
        <TabButton
          key={t.id}
          t={t}
          on={t.id === current?.id}
          idBase={idBase}
          press={longPress ? bind : null}
          onSelect={onSelect}
          register={(el) => {
            if (el) refs.current.set(t.id, el);
            else refs.current.delete(t.id);
          }}
        />
      ))}
    </div>
  );
  return (
    <>
      {end ? (
        <div className="kb-panel__strip">
          {list}
          <span className="kb-panel__strip-end">{end}</span>
        </div>
      ) : (
        list
      )}
      {pressed ? createPortal(<LongPressLabelView label={pressed} />, document.body) : null}
    </>
  );
}

/**
 * Puts the scroller at its top when another tab opens. A component of its own, before the body: layout effects run
 * in that order, so a body that goes to one of its rows by itself has the last word.
 */
function FromTop({ box, tab }: { box: { readonly current: HTMLElement | null }; tab: string }): null {
  useLayoutEffect(() => {
    if (box.current) box.current.scrollTop = 0;
  }, [box, tab]);
  return null;
}

/** The open tab's body, and the panel's one scroller. `fill`: no padding and no scrolling, for a body with its own. */
export function PanelBody({ idBase, active, fill = false, className, children }: { idBase: string; active: string; fill?: boolean; className?: string; children: ReactNode }): ReactElement {
  const box = useRef<HTMLDivElement>(null);
  return (
    <div ref={box} role="tabpanel" id={`${idBase}-panel`} aria-labelledby={`${idBase}-tab-${active}`} tabIndex={0} className={cx("kb-panel__body", fill && "kb-panel__body--fill", className)}>
      <FromTop box={box} tab={active} />
      {children}
    </div>
  );
}

/** One tab of the closed panel. Its own component so that the badge hook runs in a stable order. */
function MiniTab<Id extends string>({ t: tab, onOpen }: { t: PanelTab<Id>; onOpen: (id: Id) => void }): ReactElement {
  const t = useMarked(tab);
  const n = usePending(t);
  return (
    <button type="button" className="kb-panel__mini-btn" aria-label={`Open ${t.label}${restOfName(t, n)}`} title={tipOf(t)} onClick={() => onOpen(t.id)} {...t.attrs}>
      <span className="kb-panel__tab-icon">
        {t.icon}
        <Signs t={t} n={n} />
      </span>
    </button>
  );
}

/** The closed panel on a computer: a 44 px strip. No body is mounted; a tab's icon opens the panel on that tab. */
export function PanelMini<Id extends string>({
  id,
  label,
  tabs,
  onOpenTab,
  onExpand,
  onHide,
  top,
  attrs,
  expandAttrs,
  hideAttrs,
  tabAttrs,
  badgeAttrs,
  className,
}: {
  id?: string;
  label: string;
  tabs: readonly PanelTab<Id>[];
  onOpenTab: (id: Id) => void;
  onExpand: () => void;
  onHide?: () => void;
  /** What the page says above the tabs. */
  top?: ReactNode;
  attrs?: Attrs;
  expandAttrs?: Attrs;
  hideAttrs?: Attrs;
  /** In place of the tab's own `attrs` and `badgeAttrs`: the strip and the open panel are two sets of controls. */
  tabAttrs?: (tab: PanelTab<Id>) => Attrs;
  badgeAttrs?: (tab: PanelTab<Id>) => Attrs;
  className?: string;
}): ReactElement {
  return (
    <aside className={cx("kb-panel", "kb-panel__mini", className)} id={id} aria-label={label} {...attrs}>
      <div className="kb-panel__mini-scroll">
        <button type="button" className="kb-panel__mini-btn" aria-label="Expand panels" title="Expand panels" onClick={onExpand} {...expandAttrs}>
          <Icon.ArrowLeft aria-hidden="true" />
        </button>
        {top}
        {tabs.length > 0 ? (
          <div className="kb-panel__mini-tabs" role="group" aria-label="Open a panel">
            {tabs.map((t) => (
              <MiniTab key={t.id} t={{ ...t, attrs: tabAttrs ? tabAttrs(t) : t.attrs, badgeAttrs: badgeAttrs ? badgeAttrs(t) : t.badgeAttrs }} onOpen={onOpenTab} />
            ))}
          </div>
        ) : null}
        {onHide ? (
          <button type="button" className="kb-panel__mini-btn kb-panel__mini-hide" aria-label="Hide panels" title="Hide panels" onClick={onHide} {...hideAttrs}>
            <Icon.X aria-hidden="true" />
          </button>
        ) : null}
      </div>
    </aside>
  );
}

/** The head row of a phone's sheet: all of it opens and closes. `name` is the open tab's, for a strip without room for it; `badge` how many
 * things wait behind the closed sheet, which `label` says too. */
export function PanelHandle({ open, onToggle, label, controls, name, badge = 0, attrs, className }: { open: boolean; onToggle: () => void; label: string; controls: string; name?: string; badge?: number; attrs?: Attrs; className?: string }): ReactElement {
  return (
    <button type="button" className={cx("kb-panel__handle", className)} aria-expanded={open} aria-controls={controls} aria-label={label} onClick={onToggle} {...attrs}>
      {name ? <span className="kb-panel__handle-name">{name}</span> : null}
      <span className="kb-panel__grip" aria-hidden="true" />
      {badge > 0 ? (
        <span className="kb-panel__badge kb-panel__badge--inline kb-panel__handle-count" aria-hidden="true" data-tone="warn">
          {badge}
        </span>
      ) : null}
    </button>
  );
}

/** A titled part of a body. */
export function PanelSection({ title, note, action, attrs, boxRef, children }: { title: ReactNode; note?: ReactNode; action?: ReactNode; attrs?: Attrs; boxRef?: Ref<HTMLElement>; children: ReactNode }): ReactElement {
  const id = useId();
  const heading = (
    <h3 className="kb-panel__title" id={id}>
      {title}
    </h3>
  );
  return (
    <section ref={boxRef} className="kb-panel__section" aria-labelledby={id} {...attrs}>
      {note || action ? (
        <div className="kb-panel__head">
          {heading}
          {note ? <span className="kb-panel__meta">{note}</span> : null}
          {action ? <span className="kb-panel__action">{action}</span> : null}
        </div>
      ) : (
        heading
      )}
      {children}
    </section>
  );
}

/** So many rows of a list are shown at first. */
export const ROWS_SHOWN = 5;

/** A list of which the first rows are shown, the rest on a button (`step` at a time). `after` stands below it once all are shown. */
export function PanelRows<T>({ items, row, what, testId, after = null, step = Infinity }: { items: readonly T[]; row: (item: T, at: number) => ReactElement; what: string; testId?: string; after?: ReactNode; step?: number }): ReactElement {
  const list = useRef<HTMLUListElement>(null);
  const [{ from, to }, setShown] = useState({ from: 0, to: ROWS_SHOWN });
  // The button that was pressed is gone or has moved: the keyboard goes to the first of what it brought, to the row
  // itself when that is only text.
  useLayoutEffect(() => {
    const first = from > 0 ? (list.current?.children[from] as HTMLElement | undefined) : undefined;
    const control = first?.querySelector<HTMLElement>("a[href], button:not(:disabled)");
    if (first && !control) first.tabIndex = -1;
    (control ?? first)?.focus();
  }, [from]);
  const rest = items.length - to;
  const next = Math.min(rest, step);
  return (
    <>
      <ul className="kb-panel__list" ref={list} data-testid={testId}>
        {(rest > 0 ? items.slice(0, to) : items).map(row)}
      </ul>
      {rest > 0 ? (
        <div className="kb-panel__tools">
          <button type="button" className="kb-panel__btn kb-panel__btn--quiet" data-act="more" aria-label={`Show ${next} more ${what}`} onClick={() => setShown({ from: to, to: to + step })}>
            Show {next} more
          </button>
        </div>
      ) : (
        after
      )}
    </>
  );
}

/**
 * A part that stays closed until it is wanted. Its content is on the page only while it is open, so a closed one
 * asks for nothing (`Disclosure` mounts a closed body).
 */
export function PanelFold({ title, open, onOpen, testId, children }: { title: string; open: boolean; onOpen: (open: boolean) => void; testId: string; children: ReactNode }): ReactElement {
  return (
    <details
      className="kb-panel__fold"
      open={open}
      data-testid={testId}
      // The browser opens one by itself too (find in page).
      onToggle={(e) => {
        if (e.target === e.currentTarget && e.currentTarget.open !== open) onOpen(e.currentTarget.open);
      }}
    >
      <summary
        className="kb-panel__summary"
        onClick={(e) => {
          e.preventDefault();
          onOpen(!open);
        }}
      >
        {title}
      </summary>
      {open ? children : null}
    </details>
  );
}
