// CONVRESEND — the rail-level state for "put a turn back into the terminal":
// the gate (live + not blocked), ONE request in flight per rail, and the
// per-row outcome note. The paste goes through the one shared send path
// (`flattenToLine` + `sendText(..., {enter:false})`, as the prompt queue does):
// Enter is never pressed here, and prompt/answer text never reaches a toast, a
// URL or a log line.

import { useCallback, useEffect, useRef, useState } from "react";
import type { ConvRow } from "../../../api/generated/ConvRow";
import { useConfirmOptional } from "../../../components/ConfirmProvider";
import { useTermRail } from "../context";
import { usePhonePanel } from "../../../hooks/useIsMobile";
import { useLiveSessions } from "../../../hooks/useLiveSessions";
import { toast } from "../../../lib/toast";
import { refocusTermInput } from "../../commands/palette/CommandList";
import { flattenToLine } from "../../commands/palette/flatten";
import { focusTerminalPane } from "../../commands/palette/sendEntry";
import { DriveError, sendText, type Drive } from "../../phone/driveApi";
import { PromptsApiError } from "../../prompts/promptsApi";
import { textOk, validProject } from "../../prompts/promptsModel";
import { FLATTENED_CAPTION } from "../../prompts/sendPrompt";
import { usePromptActions } from "../../prompts/usePrompts";
import { useTerms } from "../../useTerms";
import { excerpt } from "../conversationRows";
import { PASTED_CAPTION } from "../now/NowQueueSeam";
import { fetchTurnPrompt } from "./turnText";
import { resendState, type ResendState } from "./resendModel";

export const LOAD_FAILED = "Could not load the full prompt";
export const TOO_LONG_CAPTION = "Too long for the queue";
export const SAVED_CAPTION = "Saved to the queue";
/** The server's cap on `ConvRow.prompt` (CONV_PROMPT_CAP): a preview this long may have been cut. */
export const PROMPT_PREVIEW_CAP = 160;

/** True when the row's visible prompt may be a cut preview of a longer prompt. */
export function previewMayBeCut(row: ConvRow): boolean {
  return [...row.prompt].length >= PROMPT_PREVIEW_CAP;
}

export interface ResendApi {
  state: ResendState;
  busy: boolean;
  /** A valid project slug when the queue is reachable; null hides Save to queue. */
  project: string | null;
  phone: boolean;
  /** The latest outcome, shown inside the row it belongs to. */
  note: { id: string; text: string } | null;
  pastePrompt: (row: ConvRow) => Promise<void>;
  pasteExcerpt: (row: ConvRow) => Promise<void>;
  saveToQueue: (row: ConvRow) => Promise<void>;
}

const declineAll = async (): Promise<boolean> => false;

function detailOf(e: unknown): string {
  if (e instanceof DriveError) return e.detail;
  return e instanceof Error ? e.message : "Send failed";
}

const PRESUMED_CAPTION = "The session link is presumed; the full prompt is read only from a verified session.";

export function useResend(args: {
  termId: string;
  harness: string;
  sid: string | undefined;
  projectSlug: string | null | undefined;
  /** BINDFIX: the sid is a guess (session_hint). It never gates a send and its turn text is never fetched. */
  presumed?: boolean;
}): ResendApi {
  const { termId, harness, sid, presumed = false } = args;
  const project = sid ? validProject(args.projectSlug) : null;
  // Outside a provider (a bare unit mount) the Claude guard declines: nothing is sent.
  const confirm = useConfirmOptional() ?? declineAll;
  const phone = usePhonePanel();
  const { onPasted } = useTermRail();
  const { terms, isLoading: termsLoading } = useTerms();
  const { rows: live } = useLiveSessions();
  const row = terms.find((t) => t.id === termId);
  const blocked = sid && !presumed ? (live.find((r) => r.session_id === sid)?.blocked ?? false) : false;
  // A stale row (its holder does not answer) takes a paste no more than a dead pane does.
  const state = resendState({ termId, paneDead: row ? row.pane_dead || row.stale : null, blocked, loading: termsLoading });
  const actions = usePromptActions(project ?? "");
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<{ id: string; text: string } | null>(null);

  // The gate is re-read after the awaited full-prompt fetch: the session may
  // have started waiting on the operator while the read was in flight.
  const stateRef = useRef(state);
  stateRef.current = state;
  const busyRef = useRef(false);
  const abortRef = useRef<AbortController | null>(null);
  useEffect(() => () => abortRef.current?.abort(), []);

  const guarded = useCallback(async (fn: (signal: AbortSignal) => Promise<void>): Promise<void> => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setNote(null);
    const ac = new AbortController();
    abortRef.current = ac;
    try {
      await fn(ac.signal);
    } finally {
      busyRef.current = false;
      if (!ac.signal.aborted) setBusy(false);
    }
  }, []);

  const send = useCallback(
    async (id: string, text: string, preview?: string): Promise<void> => {
      const line = flattenToLine(text);
      if (line === "") {
        toast.info("Nothing to send");
        return;
      }
      if (!stateRef.current.ok) return;
      const drive: Drive = { termId, harness, viewer: null, confirm };
      let declined = false;
      try {
        declined = (await sendText(drive, line, { enter: false })).kind === "declined";
      } catch (e) {
        toast.err(detailOf(e));
        return;
      }
      if (declined) return;
      const base = line !== text.trim() ? FLATTENED_CAPTION : PASTED_CAPTION;
      // The paste is the FULL prompt: when it is longer than the preview the row shows, say how much went in.
      const more = preview !== undefined && [...line].length > [...preview].length;
      setNote({ id, text: more ? `${base} (${[...line].length} characters pasted)` : base });
      onPasted?.();
      if (phone) refocusTermInput();
      else focusTerminalPane();
    },
    [termId, harness, confirm, phone, onPasted],
  );

  const fullPrompt = useCallback(
    async (row: ConvRow, signal: AbortSignal): Promise<string | null> => {
      if (!sid) return null;
      if (presumed) {
        setNote({ id: row.id, text: PRESUMED_CAPTION });
        return null;
      }
      try {
        return await fetchTurnPrompt(sid, row.n, signal);
      } catch {
        if (!signal.aborted) toast.err(LOAD_FAILED);
        return null;
      }
    },
    [sid, presumed],
  );

  const pastePrompt = useCallback(
    (row: ConvRow) =>
      guarded(async (signal) => {
        if (!stateRef.current.ok) return;
        const text = await fullPrompt(row, signal);
        if (text !== null && !signal.aborted) await send(row.id, text, row.prompt);
      }),
    [guarded, fullPrompt, send],
  );

  const pasteExcerpt = useCallback(
    (row: ConvRow) =>
      guarded(async () => {
        if (!stateRef.current.ok || row.answer === null) return;
        await send(row.id, excerpt(row.answer));
      }),
    [guarded, send],
  );

  const saveToQueue = useCallback(
    (row: ConvRow) =>
      guarded(async (signal) => {
        if (project === null) return;
        const text = await fullPrompt(row, signal);
        if (text === null || signal.aborted) return;
        if (!textOk(text)) {
          setNote({ id: row.id, text: TOO_LONG_CAPTION });
          return;
        }
        try {
          await actions.add(text);
          setNote({ id: row.id, text: SAVED_CAPTION });
        } catch (e) {
          setNote({ id: row.id, text: e instanceof PromptsApiError ? e.message : "Could not save to the queue" });
        }
      }),
    [guarded, fullPrompt, project, actions],
  );

  return { state, busy, project, phone, note, pastePrompt, pasteExcerpt, saveToQueue };
}
