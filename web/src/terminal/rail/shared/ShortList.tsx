// A list of which the first eight rows are shown, the rest with one press. The focus goes to the first row it brought.

import { Fragment, useLayoutEffect, useRef, useState, type ReactElement, type ReactNode } from "react";
import "./railLists.css";

/** So many rows are shown at first. */
export const FIRST_ROWS = 8;

export function ShortList<T>({ items, keyOf, children, testId, attrs }: { items: readonly T[]; keyOf: (item: T) => string; children: (item: T) => ReactNode; testId?: string; attrs?: Record<string, string> }): ReactElement {
  const [all, setAll] = useState(false);
  const list = useRef<HTMLUListElement>(null);
  const rest = items.length - FIRST_ROWS;
  useLayoutEffect(() => {
    if (all) (list.current?.children[FIRST_ROWS] as HTMLElement | undefined)?.querySelector<HTMLElement>("button:not(:disabled), a[href]")?.focus();
  }, [all]);
  return (
    <>
      <ul className="kb-rlist__rows" ref={list} data-testid={testId} {...attrs}>
        {(all ? items : items.slice(0, FIRST_ROWS)).map((item) => (
          <Fragment key={keyOf(item)}>{children(item)}</Fragment>
        ))}
      </ul>
      {!all && rest > 0 ? (
        <button type="button" className="kb-panel__btn kb-panel__btn--quiet kb-rlist__more" data-act="more" onClick={() => setAll(true)}>
          Show {rest} more
        </button>
      ) : null}
    </>
  );
}
