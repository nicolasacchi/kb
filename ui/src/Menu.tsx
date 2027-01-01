// DK-U0a - an anchored popover menu (variant "menu": role=menu / menuitem) or listbox (role=listbox / option).
//
// Keyboard contract (a web-code invariant): the Menu stops a key from propagating ONLY when `menuHandlesKey`
// says it consumes it. Bare letters belong to the app's dispatcher, so type-ahead is opt-in and off by default
// and web-code never turns it on. A closed Menu consumes nothing. Installs no document key listener.

import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type FocusEvent as ReactFocusEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
  type Ref,
} from "react";
import { IconBtn, type IconBtnProps } from "./IconBtn";
import { Keycap } from "./Keycap";
import "./menu.css";

export type MenuEntry = {
  id: string;
  label: string;
  icon?: ReactNode;
  keys?: string;
  onSelect: () => void;
  tone?: "danger";
  disabled?: boolean;
  /** Why the item is disabled; drawn as a visible caption. */
  reason?: string;
  /** What choosing it means, drawn as the same caption under an item that can be chosen. */
  hint?: string;
  attrs?: Record<string, string>;
  className?: string;
  /**
   * The item is a link to this address: a click with Ctrl, Shift or the middle button is the browser's (a new tab, a
   * new window), any other one runs `onSelect`. Not for an item that can be disabled.
   */
  href?: string;
};
export type MenuItem = MenuEntry | { rule: true } | { heading: string };

export interface MenuTriggerCtx {
  open: boolean;
  toggle: () => void;
  ref: Ref<HTMLButtonElement>;
  /** The id the surface's `aria-labelledby` points at: set it as the `id` of the trigger element. */
  triggerId: string;
  /** `aria-haspopup`, `aria-expanded`, `aria-controls`: spread them on the trigger. */
  aria: { "aria-haspopup": "menu" | "listbox"; "aria-expanded": boolean; "aria-controls": string | undefined };
}

export type MenuTrigger = Omit<IconBtnProps, "onClick" | "ref"> | ((ctx: MenuTriggerCtx) => ReactNode);

export interface MenuProps {
  trigger: MenuTrigger;
  items: MenuItem[];
  variant?: "menu" | "listbox";
  /** Class on the popover surface (a `.kb-popover` hook can stay). */
  className?: string;
  /** Draw the surface `position: fixed` at the trigger's rect (escapes a clipping ancestor). */
  fixed?: boolean;
  /** Which edge of the trigger the surface aligns to. Default `start`. */
  align?: "start" | "end";
  /** Opt-in type-ahead. Off by default and never enabled in web-code. */
  typeahead?: boolean;
  onOpenChange?: (open: boolean) => void;
  /**
   * `origin`: a row chosen by pointer hands the keyboard back to what had it when the trigger was pressed with the
   * mouse, when that is still there. A keyboard choice and Esc go to the trigger, as without it.
   */
  returnFocus?: "origin";
  /** Accessible name of the surface when the trigger is a render prop that does not use `triggerId`. */
  surfaceLabel?: string;
}

/** What a Menu does with a keydown. Pure. True means the Menu consumes the key (stops propagation). */
export function menuHandlesKey(
  e: { key: string },
  state: { open: boolean; itemFocused: boolean; typeahead?: boolean },
): boolean {
  if (!state.open) return false;
  switch (e.key) {
    case "Escape":
    case "ArrowUp":
    case "ArrowDown":
    case "Home":
    case "End":
      return true;
    case "Enter":
    case " ":
      return state.itemFocused;
    default:
      return !!state.typeahead && e.key.length === 1 && /\S/.test(e.key);
  }
}

const isEntry = (i: MenuItem): i is MenuEntry => "id" in i;

/** What stays free under a surface that is as tall as the window allows, in px. */
const EDGE_PX = 8;
/** A surface is never made lower than this to fit. */
const LEAST_PX = 160;

/**
 * The height a surface may have so that its last row can be reached, or undefined when it fits as it is. `top`: where
 * it begins in the window. Pure.
 */
export function menuMaxHeight(top: number, height: number, windowHeight: number): number | undefined {
  const free = windowHeight - top - EDGE_PX;
  return height > free ? Math.max(LEAST_PX, free) : undefined;
}

export function Menu({ trigger, items, variant = "menu", className, fixed, align = "start", typeahead, onOpenChange, returnFocus, surfaceLabel }: MenuProps) {
  const [open, setOpenState] = useState(false);
  const [pos, setPos] = useState<{ top: number; left?: number; right?: number } | null>(null);
  const [maxHeight, setMaxHeight] = useState<number | undefined>(undefined);
  const wrap = useRef<HTMLSpanElement>(null);
  const surface = useRef<HTMLDivElement>(null);
  const trig = useRef<HTMLButtonElement>(null);
  /** What had the focus when the trigger was pressed (`returnFocus="origin"`). */
  const origin = useRef<HTMLElement | null>(null);
  const surfaceId = useId();
  const autoTriggerId = useId();
  const triggerId = (typeof trigger === "function" ? undefined : trigger.id) ?? autoTriggerId;
  const itemRole = variant === "listbox" ? "option" : "menuitem";

  const setOpen = useCallback(
    (next: boolean) => {
      if (!next) origin.current = null;
      setOpenState(next);
      onOpenChange?.(next);
    },
    [onOpenChange],
  );
  const close = useCallback(
    (refocus: boolean) => {
      setOpen(false);
      if (refocus) trig.current?.focus();
    },
    [setOpen],
  );

  const enabled = () =>
    Array.from(surface.current?.querySelectorAll<HTMLElement>("[data-kb-menu-item]:not(:disabled)") ?? []);

  // On open: place a fixed surface, let one that is taller than the window scroll, then focus the first enabled item.
  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      setMaxHeight(undefined);
      return;
    }
    const box = surface.current;
    if (box) {
      const top = fixed && trig.current ? trig.current.getBoundingClientRect().bottom + 4 : box.getBoundingClientRect().top;
      setMaxHeight(menuMaxHeight(top, box.offsetHeight, window.innerHeight));
    }
    if (fixed && trig.current) {
      const r = trig.current.getBoundingClientRect();
      setPos(align === "end" ? { top: r.bottom + 4, right: window.innerWidth - r.right } : { top: r.bottom + 4, left: r.left });
    }
    enabled()[0]?.focus();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  // An outside pointerdown closes without stealing focus from whatever was pressed.
  useEffect(() => {
    if (!open) return;
    const away = (ev: Event) => {
      if (wrap.current && ev.target instanceof Node && !wrap.current.contains(ev.target)) close(false);
    };
    document.addEventListener("pointerdown", away, true);
    return () => document.removeEventListener("pointerdown", away, true);
  }, [open, close]);

  // Focus leaving the wrapper for an element outside it closes the menu without pulling focus back. A null
  // relatedTarget (window blur, a click on something unfocusable) stays open: the outside pointerdown handles
  // the click case.
  const onFocusOut = (e: ReactFocusEvent) => {
    const to = e.relatedTarget;
    if (open && to instanceof Node && wrap.current && !wrap.current.contains(to)) close(false);
  };

  const onKeyDown = (e: ReactKeyboardEvent) => {
    // Opened by a key: a mouse press on the trigger before it (let go elsewhere) no longer counts.
    if (!open) origin.current = null;
    const list = enabled();
    const at = list.indexOf(document.activeElement as HTMLElement);
    if (!menuHandlesKey(e, { open, itemFocused: at >= 0, typeahead })) return;
    e.stopPropagation();
    switch (e.key) {
      case "Escape":
        e.preventDefault();
        close(true);
        break;
      case "ArrowDown":
        e.preventDefault();
        list[at < 0 ? 0 : (at + 1) % list.length]?.focus();
        break;
      case "ArrowUp":
        e.preventDefault();
        list[at < 0 ? list.length - 1 : (at - 1 + list.length) % list.length]?.focus();
        break;
      case "Home":
        e.preventDefault();
        list[0]?.focus();
        break;
      case "End":
        e.preventDefault();
        list[list.length - 1]?.focus();
        break;
      case " ":
        // A link has no click of its own for Space.
        if (list[at] instanceof HTMLAnchorElement) {
          e.preventDefault();
          list[at].click();
        }
        break;
      case "Enter":
        // The focused item is a real button or link: its own click runs onSelect. Consumed, not re-implemented.
        break;
      default: {
        // Opt-in type-ahead only (menuHandlesKey is false for a letter otherwise).
        e.preventDefault();
        const k = e.key.toLowerCase();
        const from = at < 0 ? 0 : at + 1;
        const ordered = [...list.slice(from), ...list.slice(0, from)];
        ordered.find((el) => (el.textContent ?? "").trim().toLowerCase().startsWith(k))?.focus();
      }
    }
  };

  // Mousedown comes before the press moves the focus, so this is still where the keyboard was.
  const rememberOrigin = (e: ReactMouseEvent) => {
    if (open || surface.current?.contains(e.target as Node)) return;
    origin.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  };

  // Before `onSelect`, so a row that takes the focus itself still wins.
  const choose = (byPointer: boolean) => {
    const back = byPointer ? origin.current : null;
    close(false);
    // A terminal's input lies where its cursor is: giving it the focus back must not scroll to that.
    back?.focus({ preventScroll: true });
    // Gone, or nothing that takes the focus: the trigger.
    if (!back || document.activeElement !== back) trig.current?.focus();
  };

  const toggle = () => setOpen(!open);
  const aria = {
    "aria-haspopup": variant === "listbox" ? ("listbox" as const) : ("menu" as const),
    "aria-expanded": open,
    "aria-controls": open ? surfaceId : undefined,
  };

  return (
    <span
      className="kb-menu"
      ref={wrap}
      onKeyDown={onKeyDown}
      onBlur={onFocusOut}
      onMouseDown={returnFocus === "origin" ? rememberOrigin : undefined}
    >
      {typeof trigger === "function" ? (
        trigger({ open, toggle, ref: trig, aria, triggerId })
      ) : (
        <IconBtn ref={trig} {...trigger} id={triggerId} {...aria} onClick={toggle} />
      )}
      {open ? (
        <div
          ref={surface}
          id={surfaceId}
          role={variant === "listbox" ? "listbox" : "menu"}
          {...(surfaceLabel ? { "aria-label": surfaceLabel } : { "aria-labelledby": triggerId })}
          className={`kb-menu__surface${fixed ? " kb-menu__surface--fixed" : ""}${align === "end" ? " kb-menu__surface--end" : ""}${className ? ` ${className}` : ""}`}
          style={{ ...(fixed && pos ? pos : {}), ...(maxHeight === undefined ? {} : { maxHeight, overflowY: "auto" as const }) }}
        >
          {items.map((it, i) => {
            if ("rule" in it) return <div key={`r${i}`} role="separator" className="kb-menu__rule" />;
            if ("heading" in it)
              return (
                <div key={`h${i}`} role="presentation" className="kb-menu__heading">
                  {it.heading}
                </div>
              );
            if (!isEntry(it)) return null;
            const caption = it.disabled ? it.reason : it.hint;
            const shared = {
              role: itemRole,
              tabIndex: -1,
              "data-kb-menu-item": "",
              className: `kb-menu__item${it.tone === "danger" ? " kb-menu__item--danger" : ""}${it.className ? ` ${it.className}` : ""}`,
              "aria-describedby": caption ? `${surfaceId}-${it.id}-reason` : undefined,
              ...it.attrs,
            };
            const content = (
              <>
                {it.icon ? <span className="kb-menu__icon">{it.icon}</span> : null}
                <span className="kb-menu__label">{it.label}</span>
                {it.keys ? <Keycap text={it.keys} /> : null}
              </>
            );
            return (
              <div key={it.id} role="none" className="kb-menu__row">
                {it.href === undefined ? (
                  <button
                    type="button"
                    {...shared}
                    disabled={it.disabled}
                    onClick={(e) => {
                      choose(e.detail > 0);
                      it.onSelect();
                    }}
                  >
                    {content}
                  </button>
                ) : (
                  <a
                    {...shared}
                    href={it.href}
                    onClick={(e) => {
                      if (e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) {
                        // Once the browser has followed the link.
                        setTimeout(() => close(false), 0);
                        return;
                      }
                      e.preventDefault();
                      choose(e.detail > 0);
                      it.onSelect();
                    }}
                  >
                    {content}
                  </a>
                )}
                {caption ? <span id={`${surfaceId}-${it.id}-reason`} className="kb-menu__reason">{caption}</span> : null}
              </div>
            );
          })}
        </div>
      ) : null}
    </span>
  );
}
