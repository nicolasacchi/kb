// DK-U0b - the shared page header: kicker, title, meta, actions, lede. A `div`, never a `<header>`: the Spine
// is the page's one banner landmark. `size` defaults to "hero", so a page that does not opt in is unchanged.

import type { ReactNode } from "react";
import "./pageheader.css";

export interface PageHeaderProps {
  /** Rendered inside the `<h1>`. */
  title: ReactNode;
  kicker?: ReactNode;
  meta?: ReactNode;
  actions?: ReactNode;
  lede?: ReactNode;
  /** An extra class on the `<h1>` itself (a caller whose title carries a test-selected class). */
  titleClassName?: string;
  className?: string;
  size?: "hero" | "title";
}

const has = (n: ReactNode) => n !== undefined && n !== null && n !== false && n !== "";

export function PageHeader({ title, kicker, meta, actions, lede, titleClassName, className, size = "hero" }: PageHeaderProps) {
  return (
    <div className={className ? `kb-pagehead ${className}` : "kb-pagehead"} data-size={size}>
      <div className="kb-pagehead__row">
        <div className="kb-pagehead__titlewrap">
          {has(kicker) ? <div className="kb-pagehead__kicker">{kicker}</div> : null}
          <h1 className={titleClassName ? `kb-pagehead__title ${titleClassName}` : "kb-pagehead__title"}>{title}</h1>
          {has(meta) ? <div className="kb-pagehead__meta">{meta}</div> : null}
        </div>
        {has(actions) ? <div className="kb-pagehead__actions">{actions}</div> : null}
      </div>
      {has(lede) ? <p className="kb-pagehead__lede">{lede}</p> : null}
    </div>
  );
}
