// DK-U0a - a keyboard-key cap: a neutral `<kbd>`. The text is literal by default (specs count the `kbd`s in places
// and match their text); `platform` is opt-in per use and swaps a literal `Ctrl`/`Cmd` for the platform's own word.

import "./keycap.css";

export interface KeycapProps {
  text: string;
  /** Opt-in: render `Ctrl` as the Command glyph on an Apple platform. Off by default (literal text). */
  platform?: boolean;
  /** Hidden from assistive tech: the control already says its key in its name. */
  decorative?: boolean;
  className?: string;
}

/** True on a macOS or iOS platform. A pure function of the string so a test can pin it. */
export function isApplePlatform(platform: string): boolean {
  return /^(Mac|iPhone|iPad|iPod)/i.test(platform);
}

/** The text a platform-mode cap shows: `Ctrl` becomes the Command glyph on Apple, everything else is literal. */
export function platformKeyText(text: string, platform: string): string {
  return isApplePlatform(platform) ? text.replace(/\bCtrl\b/g, "⌘") : text;
}

export function Keycap({ text, platform, decorative, className }: KeycapProps) {
  const shown =
    platform && typeof navigator !== "undefined" ? platformKeyText(text, navigator.platform ?? "") : text;
  return (
    <kbd className={className ? `kb-keycap ${className}` : "kb-keycap"} aria-hidden={decorative ? true : undefined}>
      {shown}
    </kbd>
  );
}
