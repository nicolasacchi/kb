// DK-U0b - the desktop door strip: icon + label links, an active mark, an attention pill. Links come through
// `renderLink` (no router import). The label is always in the DOM; it is clipped, never `display:none`, at
// tablet widths so a text locator and assistive tech still read it.

import { Fragment, type ReactNode } from "react";
import "./doorstrip.css";

export interface DoorItem {
  id: string;
  label: string;
  icon: ReactNode;
  href?: string;
  active: boolean;
  /** Attention count. Drawn only when above zero. */
  badge?: number;
  /** Extra attributes on the link (`data-testid`, ...). */
  attrs?: Record<string, string>;
}

export interface DoorStripProps {
  items: DoorItem[];
  /** Wrap `node` (the door's content) in the caller's link. The third argument carries the `kb-door` class, `aria-current`, `title` and `attrs` for the caller to spread on its link. */
  renderLink: (item: DoorItem, node: ReactNode, linkProps: DoorLinkProps) => ReactNode;
  ariaLabel?: string;
  /** The spoken form of a badge count, e.g. "3 need attention". */
  badgeSr?: (n: number) => string;
}

export interface DoorLinkProps {
  className: string;
  "aria-current": "page" | undefined;
  title: string;
  [data: `data-${string}`]: string;
}

export function defaultBadgeSr(n: number): string {
  return n === 1 ? "1 needs attention" : `${n} need attention`;
}

export function doorLinkProps(item: DoorItem): DoorLinkProps {
  return {
    ...(item.attrs as Record<`data-${string}`, string> | undefined),
    className: "kb-door" + (item.active ? " is-active" : ""),
    "aria-current": item.active ? "page" : undefined,
    title: item.label,
  };
}

export function DoorStrip({ items, renderLink, ariaLabel = "Primary", badgeSr = defaultBadgeSr }: DoorStripProps) {
  return (
    <nav className="kb-doors" aria-label={ariaLabel}>
      {items.map((item) => {
        const n = item.badge ?? 0;
        const node = (
          <>
            {item.icon}
            <span className="kb-door__label">{item.label}</span>
            {n > 0 ? (
              <>
                <span className="kb-door__badge" data-testid={`door-badge-${item.id}`} aria-hidden="true">
                  {n}
                </span>
                <span className="kb-door__sr">{`, ${badgeSr(n)}`}</span>
              </>
            ) : null}
          </>
        );
        return <Fragment key={item.id}>{renderLink(item, node, doorLinkProps(item))}</Fragment>;
      })}
    </nav>
  );
}
