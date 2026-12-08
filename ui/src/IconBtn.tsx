// PHUI-TERM (hoisted to ui/ by PH2-0A) - an icon-only phone control: a button that carries a stable `aria-label` AND `title`, and names
// itself on a long press (touch has no hover). The label is drawn through a portal to <body> (or the fullscreen element) so a clipping or
// masked ancestor (the key bar's fade) can never cut it. Handlers a caller passes still run, after the hook's.

import { forwardRef, type ButtonHTMLAttributes, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { LongPressLabelView, useLongPressLabel } from "./useLongPressLabel";

export interface IconBtnProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "aria-label" | "title" | "children"> {
  /** The control's stable name: `aria-label`, `title` and the long-press label. */
  label: string;
  icon: ReactNode;
  testId?: string;
  /** Override the native `title` (the fine-pointer tooltip). Default: the label. A caller whose title also
   *  carries a shortcut or a reason passes it here; `aria-label` stays the label. */
  titleText?: string;
  /** Called once per browser, the first time a long press shows a label (`takeLongPressHint`). `ui/` has no toast:
   *  the app that wants the hint wires its own surface here. */
  onHint?: () => void;
}

/** Where the long-press label is drawn: the fullscreen element when one is active (the top layer hides <body>), else <body>. */
function labelHost(): HTMLElement {
  const fs = document.fullscreenElement;
  return fs instanceof HTMLElement ? fs : document.body;
}

export const IconBtn = forwardRef<HTMLButtonElement, IconBtnProps>(function IconBtn(
  { label, icon, testId, titleText, onHint, onPointerDown, onPointerMove, onPointerUp, onPointerCancel, onContextMenu, ...rest },
  ref,
) {
  const { bind, label: shown } = useLongPressLabel({ onHint });
  return (
    <>
      <button
        ref={ref}
        type="button"
        aria-label={label}
        title={titleText ?? label}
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
      {shown && typeof document !== "undefined" ? createPortal(<LongPressLabelView label={shown} />, labelHost()) : null}
    </>
  );
});
