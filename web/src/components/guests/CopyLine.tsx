// GSPA1 — a command the operator copies and runs in a terminal: the revoke
// line of a key. The text is built by the board from a validated id (never from
// guest text), shown in a `<code>`, and copied by an explicit tap.

import { Icon } from "@kb/ui/icons";

function copy(text: string) {
  if (typeof navigator === "undefined" || !navigator.clipboard) return;
  void navigator.clipboard.writeText(text).catch(() => {});
}

export function CopyLine({ command, label }: { command: string; label: string }) {
  return (
    <span className="kb-guests__copyline">
      <code className="kb-guests__code">{command}</code>
      <button type="button" className="kb-guests__btn kb-guests__btn--icon" aria-label={label} onClick={() => copy(command)}>
        <Icon.Copy aria-hidden="true" />
      </button>
    </span>
  );
}

export default CopyLine;
