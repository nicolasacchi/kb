import { useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import type { Symbol } from "../api/types";
import { stickyChain, toStickySymbol } from "../lib/stickyContext";
import { useIsMobile } from "../hooks/useIsMobile";

export interface StickyContextProps {
  symbols: Symbol[];
  /// 1-based first visible line of the editor viewport.
  firstVisibleLine: number;
  onJump: (line: number) => void;
  /// When false, render nothing (reader pref off).
  enabled?: boolean;
}

const STICKY_CAP = 4;
/// PH2-CREAD-B: sticky rows are 44 px tall on a phone, so the stack is capped lower there.
const STICKY_CAP_PHONE = 2;
/// The literal gutter offset the stylesheet has always used (`left: 72px`).
export const STICKY_LEFT_FALLBACK = 72;

/// The sticky stack's left offset: the measured width of the editor's gutter column, or the historical 72 px
/// when it is not measurable (no gutter yet, not a number). Never negative.
export function stickyLeft(gutterWidth: number | null | undefined): number {
  if (gutterWidth === null || gutterWidth === undefined || !Number.isFinite(gutterWidth)) {
    return STICKY_LEFT_FALLBACK;
  }
  return Math.max(0, Math.round(gutterWidth));
}

export function stickyCap(isMobile: boolean): number {
  return isMobile ? STICKY_CAP_PHONE : STICKY_CAP;
}

/// V3.N2 — thin stack pinned above the CodeView viewport showing the
/// ancestor symbol chain for the first visible line. Click → jump to that
/// symbol's start line.
export default function StickyContext({
  symbols,
  firstVisibleLine,
  onJump,
  enabled = true,
}: StickyContextProps) {
  const isMobile = useIsMobile();
  const ref = useRef<HTMLDivElement | null>(null);
  const [gutterW, setGutterW] = useState<number | null>(null);
  const chain = useMemo(() => {
    if (!enabled || symbols.length === 0 || firstVisibleLine < 1) return [];
    return stickyChain(symbols.map(toStickySymbol), firstVisibleLine, stickyCap(isMobile));
  }, [symbols, firstVisibleLine, enabled, isMobile]);
  const visible = enabled && chain.length > 0;

  // PH2-CREAD-B: on a phone the offset follows the real gutter column (four lanes + line numbers make it
  // wider than 72 px). The editor mounts after this component's first effect, so look for it for a few frames.
  useEffect(() => {
    if (!isMobile || !visible) return;
    let raf = 0;
    let tries = 0;
    let ro: ResizeObserver | null = null;
    const find = () => {
      const g = ref.current?.parentElement?.querySelector<HTMLElement>(".cm-gutters") ?? null;
      if (!g) {
        if (tries++ < 60) raf = requestAnimationFrame(find);
        return;
      }
      const read = () => setGutterW(g.getBoundingClientRect().width);
      read();
      if (typeof ResizeObserver !== "undefined") {
        ro = new ResizeObserver(read);
        ro.observe(g);
      }
    };
    find();
    return () => {
      cancelAnimationFrame(raf);
      ro?.disconnect();
    };
  }, [isMobile, visible]);

  if (!visible) return null;

  // No style attribute on desktop: the desktop DOM stays byte-identical.
  const style = isMobile ? ({ "--kbc-sticky-left": `${stickyLeft(gutterW)}px` } as CSSProperties) : undefined;

  return (
    <div ref={ref} className="kbc-sticky-context" data-kbc-sticky-context aria-label="sticky context" style={style}>
      {chain.map((a) => (
        <button
          key={`${a.kind}:${a.name}:${a.start_line}`}
          type="button"
          className="kbc-sticky-context__row"
          onClick={() => onJump(a.start_line)}
          title={`${a.kind} ${a.name} · line ${a.start_line}`}
          data-kbc-sticky-row
          data-kbc-sticky-line={a.start_line}
        >
          <span className="kbc-sticky-context__kind">{a.kind}</span>
          <span className="kbc-sticky-context__name">{a.name}</span>
        </button>
      ))}
    </div>
  );
}
