// FILEDELETE — the bin of a file that was sent into a terminal: on its row in "You sent", and with words where the file
// is open. It asks first, and says afterwards what became of the copy in kb. The file cannot come back, so there is no
// undo. What stands on the prompt is not touched. Absent when the terminal service is too old for it: never a bin that
// fails.

import { useQueryClient } from "@tanstack/react-query";
import { useRef, useState, useSyncExternalStore, type ReactElement } from "react";
import { flushSync } from "react-dom";
import { Icon } from "@kb/ui/icons";
import { invalidateNow } from "../../api/eventRefresh";
import { getFileDelete, subscribeFileDelete } from "../../api/terms";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { knownIdentity } from "../../hooks/useArtifactHost";
import { toast } from "../../lib/toast";
import { agentName, hasNoConversation } from "../harnessCaps";
import { DriveError } from "../phone/driveApi";
import { useTermRail } from "../rail/context";
import { shortName, wasSent } from "./attachedModel";
import { displayName } from "./displayName";
import { rowOf } from "./fileOpen";
import { deleteSent } from "./filesApi";
import { KEPT_KEY } from "./keptApi";
import { errText } from "./railShared";
import { dropUploaded } from "./uploadRunner";

function Question({ harness }: { harness: string }): ReactElement {
  const keeps = knownIdentity()?.terminal?.files !== null;
  return (
    <>
      <p>
        It is removed from this terminal{keeps ? " and from kb" : ""}.{hasNoConversation(harness) ? "" : ` What ${agentName(harness)} has read stays in its conversation.`}
      </p>
      {keeps ? <p>The copy in kb stays when something there needs it, or when another terminal has the same file.</p> : null}
    </>
  );
}

/** What is said when it is gone. */
function told(name: string, kb: string): void {
  if (kb === "needed") toast.info(`Deleted ${name}. Its copy in kb stays: something needs it.`);
  else if (kb === "failed") toast.err(`Deleted ${name} here, but not its copy in kb. You find it under Add, From kb.`);
  else toast.ok(`Deleted ${name}.`);
}

/** The next row in the list, or the one before, or Add: the keyboard goes there when this row leaves. */
function neighbour(row: HTMLElement | null): HTMLElement | null {
  const near = row?.nextElementSibling ?? row?.previousElementSibling ?? null;
  return near?.querySelector<HTMLElement>("button:not(:disabled)") ?? document.querySelector<HTMLElement>('[data-testid="files-add"]');
}

/** `stored` is the name in the terminal's upload folder. `open`: the file is open, at this address; `close` it when it is gone. */
export function DeleteSent({ termId, stored, open }: { termId: string; stored: string; open?: { href: string; close: () => void } }): ReactElement | null {
  const can = useSyncExternalStore(subscribeFileDelete, getFileDelete, getFileDelete);
  const confirm = useConfirmOptional();
  const { harness } = useTermRail();
  const qc = useQueryClient();
  const button = useRef<HTMLButtonElement>(null);
  const [busy, setBusy] = useState(false);
  if (!can || confirm === null || !wasSent(stored)) return null;
  const name = displayName(shortName(stored));
  const go = async (): Promise<void> => {
    if (!(await confirm({ title: `Delete ${name}?`, body: <Question harness={harness} />, confirmLabel: "Delete", cancelLabel: "Keep it", danger: true }))) return;
    setBusy(true);
    const held = (): boolean => open !== undefined || document.activeElement === button.current || document.activeElement === document.body;
    const row = (open === undefined ? button.current : rowOf(open.href))?.closest<HTMLElement>("li") ?? null;
    try {
      const { kb } = await deleteSent(termId, stored);
      told(name, kb);
      const next = neighbour(row);
      const goThere = held();
      // The layer gives the focus back to the row as it closes: this one has to come after it.
      if (open !== undefined) flushSync(open.close);
      if (goThere) next?.focus({ preventScroll: true });
      dropUploaded(termId, stored);
      if (kb === "removed") invalidateNow(qc, { queryKey: KEPT_KEY });
    } catch (e) {
      const gone = e instanceof DriveError && e.status === 404;
      toast.err(gone ? `${name} was not deleted: it is not there any more, or this terminal does not run.` : `${name}: ${errText(e, "Could not delete the file.")}`);
    } finally {
      setBusy(false);
      invalidateNow(qc, { queryKey: ["term", "files", termId, "up"] });
    }
  };
  return (
    <button
      ref={button}
      type="button"
      className={open === undefined ? "kb-rlist__act" : "kb-panel__btn"}
      data-act="delete"
      aria-label={open === undefined ? `Delete ${name}` : undefined}
      title={open === undefined ? "Delete" : undefined}
      disabled={busy}
      onClick={() => void go()}
    >
      {open === undefined ? <Icon.Trash aria-hidden="true" /> : "Delete"}
    </button>
  );
}
