// One button in the Changes tab of a session in a copy that kb made: it writes the request into the message box and
// sends nothing.

import { useRef, useState, type ReactElement } from "react";
import type { TermChangesAnswer } from "../../api/generated/TermChangesAnswer";
import { focusTerminalPane } from "../commands/palette/sendEntry";
import { sendText } from "../phone/driveApi";
import { sendFailed } from "../phone/openWith";
import { useTermRail } from "../rail/context";
import { wayOut } from "./waysOut";

export function AskWayOut({ changes }: { changes: TermChangesAnswer }): ReactElement | null {
  const { termId, harness, onPasted } = useTermRail();
  // What was written, and for which terminal: another one, or another request, has its own.
  const [written, setWritten] = useState<string | null>(null);
  const busy = useRef(false);
  const way = wayOut(changes);
  if (way === null) return null;
  const what = `${termId} ${way.text}`;
  const write = async (): Promise<void> => {
    if (busy.current) return;
    busy.current = true;
    try {
      await sendText({ termId, harness, viewer: null, confirm: async () => false }, way.text, { enter: false });
      setWritten(what);
      // On a phone the panel is over the message box.
      if (onPasted === undefined) focusTerminalPane();
      else onPasted();
    } catch (e) {
      sendFailed(e);
    } finally {
      busy.current = false;
    }
  };
  return (
    <>
      <button type="button" className="kb-chgrail__btn" data-testid="changes-way-out" onClick={() => void write()}>
        {way.label}
      </button>
      <p className="kb-chgrail__hint" role="status" data-testid="changes-way-out-note">
        {written === what ? "Written into the message box, not sent. Read it and send it." : "Writes the request into the message box. You send it."}
      </p>
    </>
  );
}
