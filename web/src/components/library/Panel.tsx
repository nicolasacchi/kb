import { useEffect, useRef, type KeyboardEvent, type ReactNode } from "react";
import { SlimSheet } from "../chrome/NavPanels";

// What a Library button opens: a panel under it on the computer, the slim sheet on a phone. The content is the same.
// Not a menu: it holds folders, switches and headings, and it stays open while they are used.
export default function Panel({
  id,
  title,
  open,
  onClose,
  phone,
  wide = false,
  trigger,
  children,
}: {
  id: string;
  title: string;
  open: boolean;
  onClose: () => void;
  phone: boolean;
  wide?: boolean;
  /** The button. It is part of the panel's place, so a press on it is not a press outside. */
  trigger: ReactNode;
  children: ReactNode;
}) {
  const wrap = useRef<HTMLSpanElement>(null);
  const box = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  useEffect(() => {
    close.current = onClose;
  });

  useEffect(() => {
    if (!open || phone) return;
    box.current?.focus({ preventScroll: true });
    const away = (e: Event) => {
      if (e.target instanceof Node && !wrap.current?.contains(e.target)) close.current();
    };
    document.addEventListener("pointerdown", away, true);
    return () => document.removeEventListener("pointerdown", away, true);
  }, [open, phone]);

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
      wrap.current?.querySelector<HTMLElement>("[aria-haspopup]")?.focus();
    }
    // The page's own keys (j, k, the arrows) belong to the list behind it.
    if (e.key !== "Tab") e.stopPropagation();
  };

  return (
    <span
      className="kb-lib__anchor"
      ref={wrap}
      onBlur={(e) => {
        // Tab out closes. A null relatedTarget (a click on plain text, the window lost the focus) does not.
        const to = e.relatedTarget;
        if (open && !phone && to instanceof Node && !e.currentTarget.contains(to)) onClose();
      }}
    >
      {trigger}
      {open &&
        (phone ? (
          <SlimSheet title={title} id={id} onClose={onClose}>
            <div className="kb-lib__panel kb-lib__panel--sheet">{children}</div>
          </SlimSheet>
        ) : (
          <div
            ref={box}
            id={id}
            role="dialog"
            aria-label={title}
            tabIndex={-1}
            className={`kb-popover kb-lib__panel${wide ? " kb-lib__panel--wide" : ""}`}
            onKeyDown={onKeyDown}
          >
            {children}
          </div>
        ))}
    </span>
  );
}
