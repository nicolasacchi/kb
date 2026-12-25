import {
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
} from "react";
import { useIsMobile } from "../../hooks/useIsMobile";
import {
  DOCK_DEFAULT,
  DOCK_MIN,
  clampDock,
  dockForKey,
  dockMax,
  readDockWidth,
  writeDockWidth,
} from "../../lib/dockWidth";

/// On the root, not on `.detail`: the status pill outside the reader keeps clear of the dock with the same value.
function paint(px: number): void {
  document.documentElement.style.setProperty("--kb-dock-w", `${px}px`);
}

/// The reader dock's left edge: a drag, the arrow keys, or a double click for
/// the usual width. A drag writes the CSS property only, so it renders nothing;
/// the width is stored once, at the end. A phone has a sheet, not a column.
export default function DockGrip() {
  const isMobile = useIsMobile();
  const [width, setWidth] = useState(readDockWidth);
  const [dragging, setDragging] = useState(false);
  const drag = useRef<{ x: number; from: number; at: number } | null>(null);

  useLayoutEffect(() => paint(width), [width]);
  if (isMobile) return null;

  const shown = clampDock(width, window.innerWidth);
  const settle = (px: number) => {
    setWidth(px);
    writeDockWidth(px);
  };
  const down = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.currentTarget.setPointerCapture?.(e.pointerId);
    drag.current = { x: e.clientX, from: shown, at: shown };
    setDragging(true);
  };
  const move = (e: PointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d) return;
    d.at = clampDock(d.from + d.x - e.clientX, window.innerWidth);
    paint(d.at);
  };
  const up = () => {
    const d = drag.current;
    if (!d) return;
    drag.current = null;
    setDragging(false);
    if (d.at !== d.from) settle(d.at);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const next = dockForKey(e.key, shown, window.innerWidth);
    if (next === null) return;
    e.preventDefault();
    settle(next);
  };

  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label="Width of the side panel"
      aria-valuemin={DOCK_MIN}
      aria-valuemax={dockMax(window.innerWidth)}
      aria-valuenow={shown}
      aria-valuetext={`${shown} pixels`}
      tabIndex={0}
      title="Drag, or use the arrow keys. Double click for the usual width."
      className="kb-dock__grip"
      data-dragging={dragging ? "" : undefined}
      onPointerDown={down}
      onPointerMove={move}
      onPointerUp={up}
      onLostPointerCapture={up}
      onKeyDown={onKeyDown}
      onDoubleClick={() => settle(DOCK_DEFAULT)}
    />
  );
}
