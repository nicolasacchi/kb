// The desk's own controls, in the results strip under the code: save the
// workspace, and pick a layout.
//
// The layout menu is `position: fixed` at the button's own place: the strip
// sits in a resizable panel that clips everything it holds, and the menu opens
// upward out of it.

import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { rovingIndex } from "@kb/ui/rowKeys";
import { Icon } from "../components/iconSet";
import { DESK_PRESETS, DESK_PRESET_NAMES } from "./presets";
import type { DeskApi } from "./useDesk";

export interface DeskActionsProps {
  desk: DeskApi;
  /// Absent on a host without workspaces: then there is no button.
  onSaveWorkspace?: () => void;
}

export default function DeskActions({ desk, onSaveWorkspace }: DeskActionsProps) {
  const { preset, dirty } = desk.state;
  const [menuAt, setMenuAt] = useState<{ right: number; bottom: number } | null>(null);
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const open = menuAt !== null;

  function items(): HTMLElement[] {
    return Array.from(wrapRef.current?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? []);
  }

  useEffect(() => {
    if (!open) return;
    items()[0]?.focus();
    const onDown = (e: PointerEvent) => {
      if (e.target instanceof Node && !wrapRef.current?.contains(e.target)) setMenuAt(null);
    };
    // The menu stands where the button was when it opened.
    const onResize = () => setMenuAt(null);
    document.addEventListener("pointerdown", onDown, true);
    window.addEventListener("resize", onResize);
    return () => {
      document.removeEventListener("pointerdown", onDown, true);
      window.removeEventListener("resize", onResize);
    };
  }, [open]);

  function toggle() {
    const box = triggerRef.current?.getBoundingClientRect();
    setMenuAt(
      open || !box
        ? null
        : { right: window.innerWidth - box.right, bottom: window.innerHeight - box.top + 6 },
    );
  }

  function choose(run: () => void) {
    run();
    setMenuAt(null);
    triggerRef.current?.focus();
  }

  function onKeyDown(e: ReactKeyboardEvent) {
    if (!open) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      setMenuAt(null);
      triggerRef.current?.focus();
      return;
    }
    const all = items();
    const next = rovingIndex(e.key, all.indexOf(document.activeElement as HTMLElement), all.length);
    if (next === null) return;
    e.preventDefault();
    e.stopPropagation();
    all[next]?.focus();
  }

  return (
    <div className="kbc-desk__preset-chip" data-desk-preset-chip ref={wrapRef} onKeyDown={onKeyDown}>
      {onSaveWorkspace && (
        <button
          type="button"
          className="kbc-desk__save-workspace-btn"
          data-cmd="desk.save-workspace"
          onClick={onSaveWorkspace}
          title="Save workspace: the open files, the layout and the ref as a named set"
        >
          <Icon.Layers />
          Save workspace
        </button>
      )}
      <button
        type="button"
        ref={triggerRef}
        className="kbc-desk__preset-btn"
        aria-haspopup="menu"
        aria-expanded={open}
        data-cmd="desk.preset"
        onClick={toggle}
        title="Layout: which panels stand beside the code"
      >
        Layout: {DESK_PRESETS[preset].label}
        {dirty && <span className="kbc-desk__preset-dirty"> · edited</span>}
      </button>
      {menuAt && (
        <div className="kbc-desk__preset-menu" role="menu" aria-label="layout" style={menuAt}>
          {DESK_PRESET_NAMES.map((n) => (
            <button
              key={n}
              type="button"
              role="menuitem"
              className={"kbc-desk__preset-item" + (n === preset ? " is-on" : "")}
              aria-current={n === preset ? "true" : undefined}
              data-desk-preset-item={n}
              onClick={() => choose(() => desk.applyPreset(n))}
            >
              <span className="kbc-desk__preset-item-name">{DESK_PRESETS[n].label}</span>
              <span className="kbc-desk__preset-item-hint">{DESK_PRESETS[n].hint}</span>
            </button>
          ))}
          <button
            type="button"
            role="menuitem"
            className="kbc-desk__preset-item"
            data-desk-preset-item="reset"
            onClick={() => choose(desk.equalise)}
          >
            <span className="kbc-desk__preset-item-name">Reset</span>
            <span className="kbc-desk__preset-item-hint">back to this layout's own sizes</span>
          </button>
        </div>
      )}
    </div>
  );
}
