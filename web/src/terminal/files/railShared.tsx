// FXUI / FXKEPT — the small pieces the Files tab's sections share: byte and
// time formatting, the typed-error line, the paste button (path only, no
// Enter) and the kept-original download button. Names and server words are
// DATA: every one renders as a React text node through `displayName`.

import { useState, type ReactElement } from "react";
import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import { toast } from "../../lib/toast";
import { writeRefs, writtenSentence } from "../attach/attach";
import { useTermRail } from "../rail/context";
import { DriveError } from "../phone/driveApi";
import { displayName } from "./displayName";
import { downloadKept, pastePath } from "./filesApi";

export function fmtBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MiB`;
}

export function fmtTime(unix: number): string {
  return unix > 0 ? new Date(unix * 1000).toISOString().slice(0, 16).replace("T", " ") : "";
}

export const errText = (e: unknown, fallback: string): string => (e instanceof DriveError ? e.detail : fallback);

/**
 * Paste a path into the terminal prompt, no Enter. A refusal is a toast with the server's words. With `answer` (a
 * file that was uploaded) it is written as every uploaded file is, in the form the agent reads.
 */
export function PasteButton({ termId, text, answer }: { termId: string; text: string; answer?: FileUploadAnswer }): ReactElement {
  const [busy, setBusy] = useState(false);
  const { harness, onPasted } = useTermRail();
  const go = async (): Promise<void> => {
    setBusy(true);
    try {
      if (answer !== undefined) {
        const written = await writeRefs(termId, [answer], { harness });
        if (written.length === 0) return;
        toast.ok(writtenSentence(harness, written));
        onPasted?.();
        return;
      }
      await pastePath(termId, text);
      toast.ok("Path pasted. Press Enter in the terminal to use it.");
      onPasted?.();
    } catch (e) {
      toast.err(errText(e, "Could not paste the path."));
    } finally {
      setBusy(false);
    }
  };
  return (
    <button type="button" className="kb-filesrail__btn" data-act="paste" disabled={busy} onClick={() => void go()}>
      Paste path into terminal
    </button>
  );
}

/** Download the stored original of a kept file: the same blob + anchor path as any download. */
export function DownloadKept({
  termId,
  id,
  name,
  label = "Download original",
  act = "download-kept",
}: {
  termId: string;
  id: string;
  name: string;
  label?: string;
  act?: string;
}): ReactElement {
  const [busy, setBusy] = useState(false);
  const go = async (): Promise<void> => {
    setBusy(true);
    try {
      await downloadKept(termId, id, name);
    } catch (err) {
      toast.err(`${displayName(name)}: ${errText(err, "Could not download the original.")}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <button type="button" className="kb-filesrail__btn" data-act={act} disabled={busy} onClick={() => void go()}>
      {label}
    </button>
  );
}
