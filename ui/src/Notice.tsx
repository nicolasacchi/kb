// DK-U0a - a one-line notice strip: a tone, a leading icon, the message, optional actions and an optional
// Dismiss. In flow, never fixed: where it sits (and whether it is fixed) is the caller's choice.

import type { ReactNode } from "react";
import { IconBtn } from "./IconBtn";
import { Icon } from "./icons";
import "./notice.css";

export type NoticeTone = "info" | "warn" | "danger";

export interface NoticeProps {
  tone?: NoticeTone;
  children: ReactNode;
  /** Buttons or links drawn after the message. */
  actions?: ReactNode;
  /** When set, an `X` button named exactly "Dismiss" is drawn and calls this. */
  onDismiss?: () => void;
  /** Replace the tone's default leading icon. */
  icon?: ReactNode;
  className?: string;
  /** Extra `data-*` attributes (e2e hooks). */
  attrs?: Record<string, string>;
}

const TONE_ICON: Record<NoticeTone, () => ReactNode> = {
  info: () => <Icon.Info aria-hidden="true" />,
  warn: () => <Icon.Warn aria-hidden="true" />,
  danger: () => <Icon.Warn aria-hidden="true" />,
};

export function Notice({ tone = "info", children, actions, onDismiss, icon, className, attrs }: NoticeProps) {
  return (
    <div
      className={`kb-notice kb-notice--${tone}${className ? ` ${className}` : ""}`}
      role={tone === "info" ? "status" : "alert"}
      {...attrs}
    >
      <span className="kb-notice__icon">{icon ?? TONE_ICON[tone]()}</span>
      <span className="kb-notice__msg">{children}</span>
      {actions ? <span className="kb-notice__actions">{actions}</span> : null}
      {onDismiss ? (
        <IconBtn label="Dismiss" icon={<Icon.X aria-hidden="true" />} size="sm" onClick={onDismiss} />
      ) : null}
    </div>
  );
}
