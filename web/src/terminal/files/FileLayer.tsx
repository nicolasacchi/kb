// The To review page's file layer, over the Files tab. A chunk of its own (`fileOpen.tsx` loads it): the Markdown
// code comes with it, and only once a file is opened.

import { useRef, type ReactElement } from "react";
import { useReaderLook } from "../convview/useReaderLook";
import { useTermLayer } from "../phone/useSheetHistory";
import { SeeFileLayer } from "../review/SeeFileLayer";
import type { SeePaper } from "../review/toSeeModel";
import "../review/review.css";
import "../review/toSee.css";

export interface FileLayerProps {
  termId: string;
  file: SeePaper;
  href: string;
  plain: boolean;
  phone: boolean;
  saving: boolean;
  onSave: () => void;
  onClose: () => void;
}

/** A modal dialog takes Back by itself where the browser has CloseWatcher; two takers would be one too many. */
const takesBack = (): boolean => "CloseWatcher" in window;

export default function FileLayer({ termId, phone, onSave, onClose, ...rest }: FileLayerProps): ReactElement {
  // It is not inside the terminal's panel: the colours are asked for by its id.
  const nowhere = useRef<HTMLElement>(null);
  const look = useReaderLook(nowhere, phone, { termId });
  // Without CloseWatcher a Back would close the phone's sheet under the open file.
  useTermLayer(!takesBack(), onClose);
  return <SeeFileLayer termId={termId} phone={phone} look={look} onSave={onSave} onClose={onClose} {...rest} />;
}
