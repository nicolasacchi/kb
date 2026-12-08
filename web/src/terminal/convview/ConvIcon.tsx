// PHUICONV - the Conversation view's icons, one wrapper per glyph. The desktop view keeps its own
// private inline SVGs byte for byte; the phone view draws the shared `@kb/ui` icons. ONE tree: a
// call site names the glyph and says which face it wants, there is no second copy of the markup.
// (A follow-up may unify both once a pixel-equal check passes; until then this wrapper is the seam.)

import { createContext, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";

/**
 * Whether the view is the phone's (`ConvView` provides it). A list row, a tool line or a code panel
 * reads it instead of taking a prop, so the memoised rows keep their equality checks.
 */
export const ConvPhoneContext = createContext(false);

/** The glyphs whose desktop face is a private SVG. */
export type ConvIconName = "raw" | "copy" | "codecopy" | "codecopied" | "chevron" | "latest";

const PHONE_SIZE: Record<ConvIconName, number> = {
  raw: 20,
  copy: 20,
  codecopy: 20,
  codecopied: 20,
  chevron: 14,
  latest: 20,
};

export function ConvIcon({ name, phone }: { name: ConvIconName; phone: boolean }): ReactElement {
  if (phone) {
    const px = PHONE_SIZE[name];
    const p = { width: px, height: px, "aria-hidden": true as const, focusable: false as const, className: name === "chevron" ? "kb-convview__phoneico kb-convview__disc-chev" : "kb-convview__phoneico" };
    switch (name) {
      case "raw":
        return <Icon.Scrollback {...p} />;
      case "copy":
      case "codecopy":
        return <Icon.Copy {...p} />;
      case "codecopied":
        return <Icon.Check {...p} />;
      case "chevron":
        return <Icon.Chevron {...p} />;
      case "latest":
        return <Icon.ChevDown {...p} />;
    }
  }
  switch (name) {
    case "raw":
      return (
        <svg className="kb-convview__ico" viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" focusable="false">
          <rect x="2.5" y="2.5" width="11" height="11" rx="1.5" fill="none" stroke="currentColor" strokeWidth="1.4" />
          <path d="M5 6l2 2-2 2M8.5 10.5H11" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
    case "copy":
      return (
        <svg className="kb-convview__icon" viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" focusable="false">
          <rect x="5.5" y="5.5" width="8" height="8" rx="1.5" fill="none" stroke="currentColor" strokeWidth="1.3" />
          <path d="M10.5 3.5v-.5a1.5 1.5 0 0 0-1.5-1.5H4A1.5 1.5 0 0 0 2.5 3v5A1.5 1.5 0 0 0 4 9.5h.5" fill="none" stroke="currentColor" strokeWidth="1.3" />
        </svg>
      );
    case "codecopy":
      return (
        <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" focusable="false" className="kb-cvmd__copyicon">
          <rect x="5.5" y="5.5" width="8" height="8" rx="1.5" fill="none" stroke="currentColor" strokeWidth="1.4" />
          <path d="M10.5 3.5v-.5a1 1 0 0 0-1-1h-6a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h.5" fill="none" stroke="currentColor" strokeWidth="1.4" />
        </svg>
      );
    case "codecopied":
      return (
        <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" focusable="false" className="kb-cvmd__copyicon">
          <path d="M3 8.5l3.2 3.2L13 4.8" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
    case "chevron":
      return (
        <svg className="kb-convview__disc-chev" viewBox="0 0 16 16" width="12" height="12" aria-hidden="true" focusable="false">
          <path d="M6 3.5L10.5 8 6 12.5" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
    case "latest":
      return (
        <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true" focusable="false">
          <path d="M3.5 6L8 10.5 12.5 6" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      );
  }
}
