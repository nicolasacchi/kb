// A layer over the whole page: it belongs to the body, above every other layer of it. In full screen too: that
// is the whole page's (`pageFullscreen.ts`), so the body is on screen, and a layer that is open while full
// screen begins or ends stays the same element, with what was typed in it.

import type { ReactNode } from "react";
import { createPortal } from "react-dom";

export function FullscreenPortal({ children }: { children: ReactNode }) {
  return createPortal(children, document.body);
}
