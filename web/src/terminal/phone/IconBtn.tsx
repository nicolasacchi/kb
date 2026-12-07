// PHUI-TERM - an icon-only phone control: a button that carries a stable `aria-label` AND `title`, and names
// itself on a long press (touch has no hover). The label is drawn through a portal to <body> so a clipping or
// masked ancestor (the key bar's fade) can never cut it. Handlers a caller passes still run, after the hook's.

import { forwardRef, type ButtonHTMLAttributes, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { LongPressLabelView, useLongPressLabel } from "@kb/ui/useLongPressLabel";

export interface IconBtnProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "aria-label" | "title" | "children"> {
  /** The control's stable name: `aria-label`, `title` and the long-press label. */
  label: string;
  icon: ReactNode;
  testId?: string;
}

export const IconBtn = forwardRef<HTMLButtonElement, IconBtnProps>(function IconBtn(
  { label, icon, testId, onPointerDown, onPointerMove, onPointerUp, onPointerCancel, onContextMenu, ...rest },
  ref,
) {
  const { bind, label: shown } = useLongPressLabel();
  return (
    <>
      <button
        ref={ref}
        type="button"
        aria-label={label}
        title={label}
        {...(testId ? { "data-testid": testId } : {})}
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
      </button>
      {shown && typeof document !== "undefined" ? createPortal(<LongPressLabelView label={shown} />, document.body) : null}
    </>
  );
});
