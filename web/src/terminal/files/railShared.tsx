// FXUI / FXKEPT — the small pieces the Files tab's lists share: byte and
// time formatting, the typed-error line and the paste button (path only, no Enter).
// Names and server words are DATA: every one renders as a React text node
// through `displayName`.

import { createContext, useContext, useState, type ReactElement, type ReactNode } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { useNowTick } from "../../hooks/useNowTick";
import { timeAgo } from "../../lib/time";
import { toast } from "../../lib/toast";
import { writeRefs, writtenSentence, type WrittenFile } from "../attach/attach";
import { useTermRail } from "../rail/context";
import { DriveError } from "../phone/driveApi";
import { displayName } from "./displayName";
import { pastePath } from "./filesApi";

export function fmtBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MiB`;
}

const Clock = createContext<number | null>(null);

/** One clock for every age on the tab: it draws them again, it fetches nothing. */
export function RailClock({ children }: { children: ReactNode }): ReactElement {
  return <Clock.Provider value={useNowTick()}>{children}</Clock.Provider>;
}

/** How long ago; the date and time of this computer's zone in the title. Nothing for a time that is not known. */
export function When({ unix }: { unix: number }): ReactElement | null {
  const now = useContext(Clock);
  const at = new Date(unix * 1000);
  if (!(unix > 0) || Number.isNaN(at.getTime())) return null;
  return (
    <time dateTime={at.toISOString()} title={at.toLocaleString(undefined, { dateStyle: "full", timeStyle: "short" })}>
      {timeAgo(unix, now ?? Date.now())}
    </time>
  );
}

export const errText = (e: unknown, fallback: string): string => (e instanceof DriveError ? e.detail : fallback);

/**
 * Paste a path into the terminal prompt, no Enter. A refusal is a toast with the server's words. With `answer` (a
 * file that is in the terminal's uploads) it is written as every uploaded file is, in the form the agent reads.
 * `onDone`: it is on the prompt. `icon`: on a row, where the button is an icon and `name` says of what. `blocked`:
 * why nothing can be written now.
 */
export function PasteButton({ termId, text, answer, onDone, icon, blocked }: { termId: string; text: string; answer?: WrittenFile; onDone?: () => void; icon?: { name: string }; blocked?: string }): ReactElement {
  const [busy, setBusy] = useState(false);
  const { harness, onPasted } = useTermRail();
  // Not `useQueryClient`: with no provider there are no live rows to read, and the button works all the same.
  const qc = useContext(QueryClientContext);
  const go = async (): Promise<void> => {
    setBusy(true);
    try {
      if (answer !== undefined) {
        const written = await writeRefs(termId, [answer], { harness, qc });
        if (written.length === 0) return;
        toast.ok(writtenSentence(harness, written));
        onDone?.();
        onPasted?.();
        return;
      }
      await pastePath(termId, text);
      toast.ok("Path pasted. Press Enter in the terminal to use it.");
      onDone?.();
      onPasted?.();
    } catch (e) {
      toast.err(errText(e, "Could not paste the path."));
    } finally {
      setBusy(false);
    }
  };
  const label = icon === undefined ? undefined : `Put ${displayName(icon.name)} on the prompt`;
  return (
    <button
      type="button"
      className={icon === undefined ? "kb-panel__btn" : "kb-rlist__act"}
      data-act="paste"
      aria-label={label}
      title={blocked ?? (icon === undefined ? undefined : "Put on the prompt")}
      disabled={busy || blocked !== undefined}
      onClick={() => void go()}
    >
      {icon === undefined ? "Put on the prompt" : <Icon.Terminal aria-hidden="true" />}
    </button>
  );
}
