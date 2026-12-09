import type { ReactNode } from "react";
import { createPortal } from "react-dom";
import { Link, type LinkProps } from "react-router";
import { LongPressLabelView, useLongPressLabel } from "@kb/ui/useLongPressLabel";

// PH2-CSHELL — a router `Link` that is an icon-only phone control: a stable
// `aria-label` + `title`, and a long-press label (touch has no hover). It is
// `IconBtn`'s twin for navigation (a real anchor, so open-in-new-tab and the
// accessible role stay `link`). Phone-only callers: desktop never renders it.
export interface IconLinkProps extends Omit<LinkProps, "aria-label" | "title" | "children"> {
  label: string;
  icon: ReactNode;
  /// Extra children drawn after the icon (an `AttentionMark`).
  children?: ReactNode;
}

export default function IconLink({ label, icon, children, onPointerDown, onPointerMove, onPointerUp, onPointerCancel, onContextMenu, ...rest }: IconLinkProps) {
  const { bind, label: shown } = useLongPressLabel();
  return (
    <>
      <Link
        aria-label={label}
        title={label}
        {...rest}
        onPointerDown={(e) => {
          bind.onPointerDown(e);
          onPointerDown?.(e);
        }}
        onPointerMove={(e) => {
          bind.onPointerMove(e);
          onPointerMove?.(e);
        }}
        onPointerUp={(e) => {
          bind.onPointerUp(e);
          onPointerUp?.(e);
        }}
        onPointerCancel={(e) => {
          bind.onPointerCancel(e);
          onPointerCancel?.(e);
        }}
        onContextMenu={(e) => {
          bind.onContextMenu(e);
          onContextMenu?.(e);
        }}
      >
        {icon}
        {children}
      </Link>
      {shown && typeof document !== "undefined"
        ? createPortal(<LongPressLabelView label={shown} />, document.body)
        : null}
    </>
  );
}
