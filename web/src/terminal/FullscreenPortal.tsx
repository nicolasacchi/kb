// A layer over the whole page. In full screen the browser shows only the full-screen element, so the
// layer goes in there; out of it, it belongs to the body, above every other layer of the page. It
// moves as soon as full screen is entered or left (Back leaves it with no render of the owner).

import { useSyncExternalStore, type ReactNode } from "react";
import { createPortal } from "react-dom";

function subscribe(onChange: () => void): () => void {
  document.addEventListener("fullscreenchange", onChange);
  return () => document.removeEventListener("fullscreenchange", onChange);
}

const layerHost = (): Element => document.fullscreenElement ?? document.body;

export function FullscreenPortal({ children }: { children: ReactNode }) {
  return createPortal(children, useSyncExternalStore(subscribe, layerHost));
}
