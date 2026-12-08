// DK-U0b - a disclosure: a heading button that shows or hides a body. The body stays mounted and is `hidden`
// when closed, so a form inside it keeps its state. The button is a native `<button>`, so Enter and Space toggle
// it for free; this component installs no document key listener.

import { useId, useState, type ReactNode } from "react";
import { Icon } from "./icons";
import "./disclosure.css";

export interface DisclosureProps {
  title: ReactNode;
  /** A count badge after the title. Decoration (`aria-hidden`): the button's name stays the title. */
  count?: number | string;
  defaultOpen?: boolean;
  /** Browser-local persistence of the open state. Absent: nothing touches storage. */
  storageKey?: string;
  children: ReactNode;
  className?: string;
}

function readStored(key: string | undefined, fallback: boolean): boolean {
  if (!key) return fallback;
  try {
    const v = globalThis.localStorage?.getItem(key);
    return v === "1" ? true : v === "0" ? false : fallback;
  } catch {
    return fallback;
  }
}

function writeStored(key: string | undefined, open: boolean): void {
  if (!key) return;
  try {
    globalThis.localStorage?.setItem(key, open ? "1" : "0");
  } catch {
    /* storage unavailable: the open state is just not remembered */
  }
}

export function Disclosure({ title, count, defaultOpen = false, storageKey, children, className }: DisclosureProps) {
  const [open, setOpen] = useState(() => readStored(storageKey, defaultOpen));
  const bodyId = useId();
  const hasCount = count !== undefined && count !== null && count !== "";
  return (
    <section className={className ? `kb-disclosure ${className}` : "kb-disclosure"} data-open={open ? "true" : "false"}>
      <button
        type="button"
        className="kb-disclosure__head"
        aria-expanded={open}
        aria-controls={bodyId}
        onClick={() => {
          const next = !open;
          setOpen(next);
          writeStored(storageKey, next);
        }}
      >
        <span className="kb-disclosure__chev" aria-hidden="true">
          <Icon.Chevron />
        </span>
        <span className="kb-disclosure__title">{title}</span>
        {hasCount ? (
          <span className="kb-disclosure__count" aria-hidden="true">
            {count}
          </span>
        ) : null}
      </button>
      <div id={bodyId} className="kb-disclosure__body" hidden={!open}>
        {children}
      </div>
    </section>
  );
}
