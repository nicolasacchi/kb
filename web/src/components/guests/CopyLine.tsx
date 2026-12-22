// GSPA1 — a command the operator copies and runs in a terminal: the revoke
// line of a key. The text is built by the board from a validated id (never from
// guest text), shown in a `<code>`, and copied by an explicit tap. The tap says
// what happened: "Copied", or, when the browser has no clipboard (a page that is
// not on a secure origin) or refuses the write, the line is selected so it can
// be copied by hand, and the caption says so. This is the only way to revoke a
// key from this page, so it must never fail silently.

import { useEffect, useRef, useState } from "react";
import { Icon } from "@kb/ui/icons";

/** How long the "Copied" or "Not copied" caption stays. */
const CAPTION_MS = 4000;

export function CopyLine({ command, label }: { command: string; label: string }) {
  const codeRef = useRef<HTMLElement>(null);
  const [state, setState] = useState<"idle" | "copied" | "manual">("idle");

  useEffect(() => {
    if (state === "idle") return undefined;
    const t = setTimeout(() => setState("idle"), CAPTION_MS);
    return () => clearTimeout(t);
  }, [state]);

  const selectLine = () => {
    const el = codeRef.current;
    if (!el || typeof window === "undefined" || typeof window.getSelection !== "function") return;
    const sel = window.getSelection();
    if (!sel) return;
    const range = document.createRange();
    range.selectNodeContents(el);
    sel.removeAllRanges();
    sel.addRange(range);
  };

  const copy = () => {
    if (typeof navigator === "undefined" || !navigator.clipboard) {
      selectLine();
      setState("manual");
      return;
    }
    navigator.clipboard.writeText(command).then(
      () => setState("copied"),
      () => {
        selectLine();
        setState("manual");
      },
    );
  };

  return (
    <>
      <span className="kb-guests__copyline">
        <code className="kb-guests__code" ref={codeRef}>
          {command}
        </code>
        <button type="button" className="kb-guests__btn kb-guests__btn--icon" aria-label={label} onClick={copy}>
          <Icon.Copy aria-hidden="true" />
        </button>
      </span>
      {state !== "idle" && (
        <p className="kb-guests__caption" role="status" data-testid="guests-copy-state">
          {state === "copied" ? "Copied" : "Not copied: the line is selected, copy it by hand."}
        </p>
      )}
    </>
  );
}

export default CopyLine;
