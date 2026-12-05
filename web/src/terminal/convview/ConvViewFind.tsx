// CVVIEW - the find slot of the Conversation view. A STUB: the find unit
// replaces this file and nothing else. The toolbar mounts it through
// `toolbarSlot`, so the list never needs an edit.

import type { ReactElement } from "react";
import type { ConvHighlight } from "./ConvText";

export interface ConvViewFindProps {
  sid: string | undefined;
  /** Set the highlight the list renders (query and the active hit). */
  onHighlight(h: ConvHighlight): void;
  /** Scroll a turn into view; false when it is not loaded yet. */
  jumpTo(turnId: string): boolean;
}

export function ConvViewFind(_props: ConvViewFindProps): ReactElement | null {
  return null;
}
