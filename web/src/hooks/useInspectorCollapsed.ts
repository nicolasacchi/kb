import { useCallback, useEffect, useState } from "react";
import { useIsMobile } from "./useIsMobile";

// v0.13.2 — shared collapse state for the design's right-rail
// inspectors (PreviewInspector on Detail, AtlasInspector on Atlas).
// One localStorage key per surface so the choice survives reloads
// without leaking across surfaces.
//
// State key: `kb:inspector-collapsed.<surface>` ("true" or "false").
// Default is false (expanded) — first-time visitors see the rail.
//
// The reader has a second key, `<surface>.narrow`, for a window up to
// DOCK_NARROW_MAX wide: there an open dock leaves the document too little room,
// so it starts as the icon rail, and what is chosen in the narrow window does
// not change the wide one.

export const DOCK_NARROW_MAX = 1100;
const NARROW_SURFACE = "detail";

function read(slot: string, fallback: boolean): boolean {
  if (typeof localStorage === "undefined") return fallback;
  try {
    const v = localStorage.getItem(`kb:inspector-collapsed.${slot}`);
    return v === null ? fallback : v === "true";
  } catch {
    return fallback;
  }
}

function write(slot: string, value: boolean) {
  try {
    localStorage.setItem(`kb:inspector-collapsed.${slot}`, value ? "true" : "false");
    // Same-tab subscribers get a custom event (`storage` events only
    // fire cross-tab).
    window.dispatchEvent(
      new CustomEvent(`kb:inspector-collapsed.${slot}`),
    );
  } catch {
    // localStorage might be denied; state still updates this turn,
    // refresh would lose it.
  }
}

export function useInspectorCollapsed(surface: string): {
  collapsed: boolean;
  toggle: () => void;
  setCollapsed: (next: boolean) => void;
} {
  const narrow = useIsMobile(DOCK_NARROW_MAX) && surface === NARROW_SURFACE;
  const slot = narrow ? `${surface}.narrow` : surface;
  const [local, setLocal] = useState(() => ({ slot, value: read(slot, narrow) }));
  // The window crossed the width: the other key decides from this render on.
  const collapsed = local.slot === slot ? local.value : read(slot, narrow);

  useEffect(() => {
    const evt = `kb:inspector-collapsed.${slot}`;
    const onChange = () => setLocal({ slot, value: read(slot, narrow) });
    window.addEventListener("storage", onChange);
    window.addEventListener(evt, onChange);
    return () => {
      window.removeEventListener("storage", onChange);
      window.removeEventListener(evt, onChange);
    };
  }, [slot, narrow]);

  const setCollapsed = useCallback(
    (next: boolean) => {
      setLocal({ slot, value: next });
      write(slot, next);
    },
    [slot],
  );

  const toggle = useCallback(() => setCollapsed(!collapsed), [setCollapsed, collapsed]);

  return { collapsed, toggle, setCollapsed };
}
