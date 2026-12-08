// PHUI-TERM - a reactive view of `keyboardOpen()` (the one soft-keyboard signal, never a raw viewport-height
// test). The probe itself is a plain function; the dock needs to RE-RENDER when it flips, so this hook re-reads
// it when the visual viewport resizes or scrolls and when focus moves in or out of an editable element.

import { useEffect, useState } from "react";
import { keyboardOpen, sampleKeyboardBaseline } from "./keyboardOpen";

export function useKeyboardOpen(): boolean {
  const [open, setOpen] = useState<boolean>(() => (typeof window === "undefined" ? false : keyboardOpen()));
  useEffect(() => {
    sampleKeyboardBaseline();
    const read = (): void => setOpen(keyboardOpen());
    read();
    const vv = window.visualViewport;
    vv?.addEventListener("resize", read);
    vv?.addEventListener("scroll", read);
    window.addEventListener("resize", read);
    document.addEventListener("focusin", read);
    document.addEventListener("focusout", read);
    return () => {
      vv?.removeEventListener("resize", read);
      vv?.removeEventListener("scroll", read);
      window.removeEventListener("resize", read);
      document.removeEventListener("focusin", read);
      document.removeEventListener("focusout", read);
    };
  }, []);
  return open;
}
