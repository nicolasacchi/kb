// DK-SESS-A - an info button with a tooltip caption. The caption is ALWAYS in the DOM (visually hidden until the
// button is hovered or focused, never `display:none`) and the button names it through `aria-describedby`, so a
// test or a screen reader still reads the words. `ui/` has no Info primitive, so this is local to the sessions page.

import { useId, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";

export function Info({
  label,
  children,
  captionTestId,
  captionClassName,
}: {
  /** The button's accessible name. */
  label: string;
  /** The caption text. */
  children: ReactNode;
  captionTestId?: string;
  captionClassName?: string;
}) {
  const id = useId();
  return (
    <span className="kb-info">
      <button type="button" className="kb-info__btn" aria-label={label} aria-describedby={id}>
        <Icon.Info aria-hidden="true" />
      </button>
      <span
        id={id}
        role="tooltip"
        className={captionClassName ? `kb-info__tip ${captionClassName}` : "kb-info__tip"}
        {...(captionTestId ? { "data-testid": captionTestId } : {})}
      >
        {children}
      </span>
    </span>
  );
}
