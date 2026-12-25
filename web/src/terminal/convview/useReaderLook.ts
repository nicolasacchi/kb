// The Conversation view's colours, face and text size for an answer that is drawn outside of it.

import { useMemo, useState, type CSSProperties, type RefObject } from "react";
import { TERM_FONT_FAMILY } from "../fonts";
import { readFont } from "../phone/fontSteps";
import { useTermFont } from "../termFont";
import { useConvTheme } from "./convTheme";
import { useConvViewPrefs } from "./convViewPrefs";
import { readerFont } from "./readerFont";

export function useReaderLook(page: RefObject<HTMLElement | null>, phone: boolean): CSSProperties {
  const stored = useConvViewPrefs();
  const desktopFont = useTermFont();
  const [phoneFont] = useState(readFont);
  const theme = useConvTheme(page);
  const { px } = readerFont(stored.font, phone ? phoneFont : desktopFont);
  return useMemo<CSSProperties>(
    () => ({ ...theme, fontFamily: TERM_FONT_FAMILY, ...(px !== null ? ({ "--kbcv-font-size": `${px}px` } as CSSProperties) : {}) }),
    [theme, px],
  );
}
