// The To review page's file layer, over the Files tab. A chunk of its own (`fileOpen.tsx` loads it): the Markdown
// code comes with it, and only once a file is opened.

import { useRef, type ReactElement } from "react";
import { useReaderLook } from "../convview/useReaderLook";
import { useTermLayer } from "../phone/useSheetHistory";
import { takesBack } from "./ListLayer";
import { SeeFileLayer, type SeeFileLayerProps } from "../review/SeeFileLayer";
import "../review/review.css";
import "../review/toSee.css";

export type FileLayerProps = Omit<SeeFileLayerProps, "look" | "href"> & { href: string };

export default function FileLayer({ termId, phone, inside, onClose, ...rest }: FileLayerProps): ReactElement {
  // It is not inside the terminal's panel: the colours are asked for by its id.
  const nowhere = useRef<HTMLElement>(null);
  const look = useReaderLook(nowhere, phone, { termId });
  // Without CloseWatcher a Back would close the phone's sheet under the open file.
  useTermLayer(inside !== true && !takesBack(), onClose);
  return <SeeFileLayer termId={termId} phone={phone} look={look} inside={inside} onClose={onClose} {...rest} />;
}
