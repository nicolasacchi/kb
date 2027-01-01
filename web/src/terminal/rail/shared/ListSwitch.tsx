// The switch of a panel tab that has more than one list (Files: For you, You sent; Knowledge: Given, Saved). One
// list is on the page at a time. The places have one width each and every number has its own place in them, so a
// number that comes or goes moves no word.
//
// It only draws. Which list is open is the tab's (`seenRows.ts` keeps it for each terminal), and it changes by a
// press alone: news changes the number, never the list.

import { useRef, type ComponentPropsWithRef, type KeyboardEvent, type ReactElement, type ReactNode } from "react";
import "./railLists.css";

export interface ListChoice<Id extends string> {
  id: Id;
  label: string;
  /** How many he has not seen yet. Said and shown only when there are some. */
  fresh?: number;
  /** How many there are, in quiet grey. */
  total?: number;
}

/** What a place's number says to a screen reader; empty without one. */
const said = (c: ListChoice<string>): string => (c.fresh ? `, ${c.fresh} new` : c.total !== undefined ? `, ${c.total}` : "");
/** A place of fixed width holds three characters. */
const short = (n: number): string => (n > 99 ? "99+" : String(n));

export function ListSwitch<Id extends string>({ choices, active, onChoose, idBase, label }: { choices: readonly ListChoice<Id>[]; active: Id; onChoose: (id: Id) => void; idBase: string; label: string }): ReactElement {
  const box = useRef<HTMLDivElement>(null);
  const onKey = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
    const at = choices.findIndex((c) => c.id === active);
    let to = -1;
    if (e.key === "ArrowRight") to = (at + 1) % choices.length;
    else if (e.key === "ArrowLeft") to = (at - 1 + choices.length) % choices.length;
    else if (e.key === "Home") to = 0;
    else if (e.key === "End") to = choices.length - 1;
    const next = choices[to];
    if (!next) return;
    e.preventDefault();
    // The panel's own strip of tabs and the page listen for these keys too.
    e.stopPropagation();
    if (next.id !== active) onChoose(next.id);
    (box.current?.children[to] as HTMLElement | undefined)?.focus();
  };
  return (
    <div ref={box} className="kb-rlist__switch" role="tablist" aria-label={label} data-testid={`${idBase}-switch`} onKeyDown={onKey}>
      {choices.map((c) => (
        <button
          key={c.id}
          type="button"
          role="tab"
          id={`${idBase}-list-${c.id}`}
          aria-selected={c.id === active}
          aria-controls={`${idBase}-list`}
          aria-label={`${c.label}${said(c)}`}
          tabIndex={c.id === active ? 0 : -1}
          className="kb-rlist__choice"
          data-list={c.id}
          onClick={() => {
            if (c.id !== active) onChoose(c.id);
          }}
        >
          <span>{c.label}</span>
          <span className="kb-rlist__num" data-fresh={c.fresh ? "" : undefined} aria-hidden="true">
            {c.fresh ? short(c.fresh) : c.total !== undefined ? short(c.total) : ""}
          </span>
        </button>
      ))}
    </div>
  );
}

/** The open list, named by its place on the switch. */
export function SwitchedList({ idBase, active, children }: { idBase: string; active: string; children: ReactNode }): ReactElement {
  return (
    <div role="tabpanel" id={`${idBase}-list`} aria-labelledby={`${idBase}-list-${active}`} className="kb-rlist__list">
      {children}
    </div>
  );
}

/** A tab with a switch, one list and a foot: the foot stands at the bottom of the panel, below the last row or under a short list. */
export function ListTab({ children, className, ...rest }: { children: ReactNode; className?: string } & Omit<ComponentPropsWithRef<"div">, "children">): ReactElement {
  return (
    <div className={className ? `kb-rlist ${className}` : "kb-rlist"} {...rest}>
      {children}
    </div>
  );
}

/** The one quiet line at the end of a tab: ways to what does not stand here. */
export function ListFoot({ children }: { children: ReactNode }): ReactElement {
  return <div className="kb-rlist__foot">{children}</div>;
}

/**
 * The line above a list. It has one height whether it is a text ("Newest first") or the button for what came
 * meanwhile ("2 new. Show"): the rows under it do not move when something arrives, only when he asks for it.
 */
export function NewLine({ waiting, onShow, children }: { waiting: number; onShow: () => void; children?: ReactNode }): ReactElement {
  return (
    <div className="kb-rlist__newline" aria-live="polite">
      {waiting > 0 ? (
        <button type="button" className="kb-rlist__show" data-act="show-new" onClick={onShow}>
          {waiting} new. Show
        </button>
      ) : (
        children
      )}
    </div>
  );
}

/** A row that was not seen before. */
export function NewDot(): ReactElement {
  return <span className="kb-rlist__dot" role="img" aria-label="New" />;
}
