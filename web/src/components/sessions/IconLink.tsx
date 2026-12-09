// PH2-SES-A - a router `Link` drawn as a 44 px icon cell on the phone. It carries a stable `aria-label` + `title`
// and names itself on a long press (touch has no hover), the same way `@kb/ui/IconBtn` does for a button.
// Phone-only: callers branch on `useIsMobile()` before rendering it.

import type { ReactNode } from "react";
import { createPortal } from "react-dom";
import { Link, type LinkProps } from "react-router-dom";
import { LongPressLabelView, useLongPressLabel } from "@kb/ui/useLongPressLabel";

export function IconLink({
  label,
  icon,
  testId,
  className,
  ...rest
}: Omit<LinkProps, "aria-label" | "title" | "children"> & {
  label: string;
  icon: ReactNode;
  testId?: string;
}) {
  const { bind, label: shown } = useLongPressLabel();
  return (
    <>
      <Link
        {...rest}
        className={className}
        aria-label={label}
        title={label}
        {...(testId ? { "data-testid": testId } : {})}
        onPointerDown={bind.onPointerDown}
        onPointerMove={bind.onPointerMove}
        onPointerUp={bind.onPointerUp}
        onPointerCancel={bind.onPointerCancel}
        onContextMenu={bind.onContextMenu}
      >
        {icon}
      </Link>
      {shown && typeof document !== "undefined"
        ? createPortal(<LongPressLabelView label={shown} />, document.body)
        : null}
    </>
  );
}
