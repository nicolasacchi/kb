// One terminal of a page about switching the machine off or on: a closed row of at most two lines, its own button
// beside it, and the details it opens. The row is not a link: a press opens the details, the button does the rest.
// It only draws; which words and which button are the caller's.

import { useId, type KeyboardEvent, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { rovingIndex } from "@kb/ui/rowKeys";
import "./restartRow.css";

export interface RestartRowProps {
  termId: string;
  name: string;
  pinned: boolean;
  /** The tool's word; empty when the terminal does not say. */
  tool: string;
  /** The project, said for a row that stands under a named group. */
  place: string | null;
  /** In front of the second line, in its own weight: how it stands. */
  stand?: { word: string; more: string; tone: string };
  /** The second line. */
  line: string;
  phone: boolean;
  open: boolean;
  onToggle: () => void;
  /** `whole`: the terminal runs; `closed`: it has to be reopened. */
  edge: "whole" | "closed";
  action: { label: string; onPress: () => void; disabled?: boolean; main?: boolean };
  /** The mark of its tool, in front of the row. */
  mark?: ReactNode;
  /** A box to tick, in the place of the mark. */
  choice?: { on: boolean; onChange: (on: boolean) => void };
  /** The details, drawn only while the row is open. */
  children?: ReactNode;
}

export function RestartRow(p: RestartRowProps): ReactElement {
  const detailsId = useId();
  return (
    <li className={`kb-rrow${p.phone ? " kb-rrow--phone" : ""}`} data-testid="rrow" data-term={p.termId} data-edge={p.edge} data-tone={p.stand?.tone}>
      <div className="kb-rrow__line">
        {p.choice !== undefined ? (
          <label className="kb-rrow__slot kb-rrow__slot--choice">
            <input type="checkbox" checked={p.choice.on} aria-label={`Choose ${p.name}`} onChange={(e) => p.choice?.onChange(e.target.checked)} />
          </label>
        ) : p.mark !== undefined && !p.phone ? (
          <span className="kb-rrow__slot">{p.mark}</span>
        ) : null}
        <button type="button" className="kb-rrow__main" data-rrow="main" aria-expanded={p.open} aria-controls={p.open ? detailsId : undefined} onClick={p.onToggle}>
          <span className="kb-rrow__top">
            <Icon.Chevron className="kb-rrow__chev" aria-hidden="true" width={12} height={12} />
            {p.phone && p.mark !== undefined ? <span className="kb-rrow__mark">{p.mark}</span> : null}
            <span className="kb-rrow__name" dir="auto">
              {p.name}
            </span>
            {p.pinned ? <Icon.Pin className="kb-rrow__pin" width={12} height={12} aria-hidden="true" /> : null}
            {p.tool !== "" ? <span className={`kb-rrow__tool${p.phone && p.mark !== undefined ? " kb-rrow__tool--read" : ""}`}>{p.tool}</span> : null}
            {p.place !== null ? (
              <span className="kb-rrow__place" dir="auto">
                {p.place}
              </span>
            ) : null}
          </span>
          {p.stand === undefined ? (
            <span className="kb-rrow__state" data-testid="rrow-line" dir="auto">
              {p.line}
            </span>
          ) : (
            <span className="kb-rrow__second" data-testid="rrow-line">
              {p.stand.word === "" ? null : (
                <span className="kb-rrow__stand">
                  {p.stand.word}
                  {p.stand.more === "" || p.phone ? null : <small> {p.stand.more}</small>}
                </span>
              )}{" "}
              <span className="kb-rrow__state" dir="auto">
                {p.line}
              </span>
            </span>
          )}
        </button>
        {/* Not `disabled`: it keeps the focus it has. */}
        <button
          type="button"
          className={`kb-rrow__act${p.action.main === true ? " kb-rrow__act--main" : ""}`}
          data-rrow="act"
          aria-label={`${p.action.label} ${p.name}`}
          aria-disabled={p.action.disabled || undefined}
          onClick={() => {
            if (p.action.disabled !== true) p.action.onPress();
          }}
        >
          {p.action.label}
        </button>
      </div>
      {p.open ? (
        <div className="kb-rrow__details" id={detailsId} data-testid="rrow-details">
          {p.children}
        </div>
      ) : null}
    </li>
  );
}

/** Up and Down go from row to row (from a button to the next row's button), Right to the row's button, Left back. */
function onRowKeys(e: KeyboardEvent<HTMLElement>): void {
  if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
  const at = (e.target as HTMLElement).closest<HTMLElement>("[data-rrow]");
  const kind = at?.dataset.rrow;
  if (!at || kind === undefined) return;
  let to: HTMLElement | null | undefined = null;
  if (e.key === "ArrowRight" && kind === "main") to = at.parentElement?.querySelector<HTMLElement>('[data-rrow="act"]');
  else if (e.key === "ArrowLeft" && kind === "act") to = at.parentElement?.querySelector<HTMLElement>('[data-rrow="main"]');
  else {
    const all = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(`[data-rrow="${kind}"]`));
    const next = rovingIndex(e.key, all.indexOf(at), all.length);
    if (next !== null) to = all[next];
  }
  if (!to) return;
  e.preventDefault();
  to.focus();
}

/** What holds the rows, however they are grouped: the arrow keys work over all of them. */
export function RestartRows({ children }: { children: ReactNode }): ReactElement {
  return (
    <div className="kb-rrows" onKeyDown={onRowKeys}>
      {children}
    </div>
  );
}
