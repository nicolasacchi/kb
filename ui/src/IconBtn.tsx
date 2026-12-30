// PHUI-TERM (hoisted to ui/ by PH2-0A) - an icon-only phone control: a button that carries a stable `aria-label` AND `title`, and names
// itself on a long press (touch has no hover). The label is drawn through a portal to <body> (or the fullscreen element) so a clipping or
// masked ancestor (the key bar's fade) can never cut it. Handlers a caller passes still run, after the hook's.

import { forwardRef, type ButtonHTMLAttributes, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { LongPressLabelView, useLongPressLabel } from "./useLongPressLabel";
import "./iconbtn.css";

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
  /** DK-U0a: a count or word drawn on the button. The mark itself is `aria-hidden`; the name says it after the
   *  label ("add to list, 3"), unless the label already does ("comments, 3 open"). */
  badge?: number | string;
  /** DK-U0a: `accent` or `warn` colours the glyph; `default` (or absent) leaves the look as today. */
  tone?: IconBtnTone;
  /** DK-U0a: text that is ALWAYS in the DOM and visually hidden (clip, never `display:none`) below 1500 px. */
  word?: string;
  /** DK-U0a: `md` 28 px (the default look), `sm` 24 px. */
  size?: IconBtnSize;
  /** DK-U0a: extra attributes spread onto the button (e2e `data-*` hooks). */
  attrs?: Record<string, string>;
  /** DK-U0a: a shortcut shown in the tooltip: the title becomes `Label (keys)`. `aria-label` stays the label. */
  keys?: string;
}

export type IconBtnTone = "default" | "accent" | "warn";
export type IconBtnSize = "md" | "sm";

export interface IconBtnClassOpts {
  tone?: IconBtnTone;
  size?: IconBtnSize;
  word?: string;
  badge?: number | string;
  className?: string;
  /** Force the base look with every option at its default (a router `Link` that wants to wear it). */
  look?: boolean;
}

/** The class string of an IconBtn, pure, so a router `Link` can wear the look without importing the button.
 *  Returns just `className` (or "") when every option is at its default: the default button emits no class. */
export function iconBtnClass(o: IconBtnClassOpts = {}): string {
  const tone = o.tone && o.tone !== "default" ? o.tone : "";
  const small = o.size === "sm";
  const hasWord = !!o.word;
  const hasBadge = o.badge !== undefined && o.badge !== null && o.badge !== "";
  const out: string[] = [];
  if (o.look || tone || small || hasWord || hasBadge) {
    out.push("kb-ibtn");
    if (tone) out.push(`kb-ibtn--${tone}`);
    if (small) out.push("kb-ibtn--sm");
    if (hasWord) out.push("kb-ibtn--word");
    if (hasBadge) out.push("kb-ibtn--badge");
  }
  if (o.className) out.push(o.className);
  return out.join(" ");
}

/** Where the long-press label is drawn: the fullscreen element when one is active (the top layer hides <body>), else <body>. When the whole page is full screen that element is <html>, and <body> is on screen. */
function labelHost(): HTMLElement {
  const fs = document.fullscreenElement;
  return fs instanceof HTMLElement && fs !== document.documentElement ? fs : document.body;
}

export const IconBtn = forwardRef<HTMLButtonElement, IconBtnProps>(function IconBtn(
  { label, icon, testId, titleText, onHint, badge, tone, word, size, attrs, keys, onPointerDown, onPointerMove, onPointerUp, onPointerCancel, onContextMenu, ...rest },
  ref,
) {
  const { bind, label: shown } = useLongPressLabel({ onHint });
  // A caller that sets none of the new look props keeps its `className` exactly where it was in `rest`
  // (attribute order is part of the frozen markup); only a restyled button gets the composed class.
  const cls = iconBtnClass({ tone, size, word, badge, className: rest.className });
  const restored = cls === (rest.className ?? "") ? rest : { ...rest, className: cls };
  const base = titleText ?? label;
  const hasBadge = badge !== undefined && badge !== null && badge !== "";
  const spoken = hasBadge && !label.split(/[^\p{L}\p{N}]+/u).includes(String(badge)) ? `${label}, ${badge}` : label;
  return (
    <>
      <button
        ref={ref}
        type="button"
        aria-label={spoken}
        title={keys ? `${base} (${keys})` : base}
        {...(testId ? { "data-testid": testId } : {})}
        {...attrs}
        {...restored}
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
        {word ? <span className="kb-ibtn__word">{word}</span> : null}
        {hasBadge ? (
          <span className="kb-ibtn__badge" aria-hidden="true">
            {badge}
          </span>
        ) : null}
      </button>
      {shown && typeof document !== "undefined" ? createPortal(<LongPressLabelView label={shown} />, labelHost()) : null}
    </>
  );
});
