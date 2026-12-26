// "Change model": one press sends the tool's own command to the terminal, as if it had been typed there.

import { useEffect, useId, useRef, useState, type FormEvent, type ReactElement } from "react";
import { useQuery } from "@tanstack/react-query";
import { Sheet } from "@kb/ui/Sheet";
import { fetchSessionsPage } from "../../api/sessions";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { toast } from "../../lib/toast";
import { FullscreenPortal } from "../FullscreenPortal";
import { agentName } from "../harnessCaps";
import { DriveError, sendText } from "../phone/driveApi";
import { currentChoice, fullName, isModelName, modelChoices, rememberModel, switchLine, switchNote, usedModels } from "./models";
import "./model.css";

const TITLE = "Change model";
/** The line never asks: only Claude's `/bg` does (`phone/guards.ts`). */
const NEVER_ASKED = async (): Promise<boolean> => false;

export interface ModelDialogProps {
  termId: string;
  harness: string;
  onClose: () => void;
  /** The terminal is not on show: how to show it, for the question Claude may ask there. */
  showTerminal?: () => void;
}

export function ModelDialog({ termId, harness, onClose, showTerminal }: ModelDialogProps): ReactElement {
  const phone = usePhonePanel();
  const titleId = useId();
  const { rows } = useLiveSessions();
  const live = rows.find((r) => r.term === termId);
  const current = fullName(live?.status) ?? live?.model;
  const past = useQuery({
    queryKey: ["term-models", harness] as const,
    queryFn: ({ signal }) => fetchSessionsPage({ harness, limit: 50 }, signal),
    staleTime: 5 * 60_000,
    retry: false,
    enabled: harness !== "claude",
  });
  const [used] = useState(() => usedModels(harness));
  const choices = modelChoices(harness, used, rows, past.data?.sessions ?? []);
  const now = currentChoice(choices, current);
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const wanted = typed.trim();
  // An Enter while it asks something would answer that.
  const asks = live?.blocked === true;

  const dialog = useRef<HTMLDialogElement | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useEffect(() => {
    if (phone) return;
    const opener = document.activeElement as HTMLElement | null;
    const el = dialog.current;
    if (el && !el.open) {
      if (typeof el.showModal === "function") el.showModal();
      else el.setAttribute("open", "");
    }
    const onCancel = (e: Event): void => {
      e.preventDefault();
      closeRef.current();
    };
    el?.addEventListener("cancel", onCancel);
    return () => {
      el?.removeEventListener("cancel", onCancel);
      opener?.focus?.();
    };
  }, [phone]);

  const ask = async (name: string): Promise<void> => {
    const line = switchLine(harness, name);
    if (line === null || busy || asks) return;
    setBusy(true);
    setError(null);
    try {
      const r = await sendText({ termId, harness, viewer: null, confirm: NEVER_ASKED }, line, { enter: true });
      if (r.kind === "pasted-not-sent") {
        setError(`It is in the prompt, not sent: ${r.detail}`);
        setBusy(false);
        return;
      }
      rememberModel(harness, name);
      const may = harness === "claude" && showTerminal !== undefined ? " Claude may ask in the terminal to confirm." : "";
      toast.ok(`Sent ${line}.${may}`, may !== "" ? { label: "Show terminal", onClick: () => showTerminal?.() } : undefined);
      onClose();
    } catch (e) {
      setError(`Not sent: ${e instanceof DriveError ? e.detail : e instanceof Error ? e.message : String(e)}`);
      setBusy(false);
    }
  };

  const body = (
    <div className="kb-model" data-testid="model-dialog-body">
      <p className="kb-model__text" data-testid="model-now">
        {current === undefined ? `${agentName(harness)} has not said which model it runs on.` : `Now: ${current}`}
      </p>
      <div className="kb-model__list" role="group" aria-label="Models">
        {choices.map((name) => (
          <button
            key={name}
            type="button"
            className="kb-model__choice"
            data-testid={`model-choice-${name}`}
            aria-current={name === now ? "true" : undefined}
            disabled={busy || asks}
            onClick={() => void ask(name)}
          >
            {name}
          </button>
        ))}
      </div>
      <form
        className="kb-model__other"
        onSubmit={(e: FormEvent) => {
          e.preventDefault();
          void ask(wanted);
        }}
      >
        <label>
          <span>Another one, by its name</span>
          <input
            type="text"
            autoCapitalize="off"
            autoCorrect="off"
            autoComplete="off"
            spellCheck={false}
            enterKeyHint="send"
            data-testid="model-other"
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
          />
        </label>
        <button type="submit" className="kb-model__btn" data-testid="model-other-send" disabled={busy || asks || !isModelName(wanted)}>
          Change
        </button>
      </form>
      <p className="kb-model__text">{asks ? "The agent waits for your answer first." : switchNote(harness)}</p>
      {error !== null ? (
        <p role="alert" className="kb-model__text kb-model__text--err" data-testid="model-error">
          {error}
        </p>
      ) : null}
    </div>
  );

  return (
    <FullscreenPortal>
      {phone ? (
        <Sheet
          open
          slim
          peek="fit"
          full="fit"
          detent="peek"
          onDetentChange={(d) => {
            if (d === "closed") onClose();
          }}
          onClose={onClose}
          title={TITLE}
          id="kb-model-sheet"
        >
          {body}
        </Sheet>
      ) : (
        <dialog ref={dialog} className="kb-model__dialog" aria-modal="true" aria-labelledby={titleId} data-testid="model-dialog">
          <header className="kb-model__head">
            <h2 id={titleId}>{TITLE}</h2>
            <button type="button" className="kb-model__btn" data-testid="model-close" onClick={onClose}>
              Close
            </button>
          </header>
          {body}
        </dialog>
      )}
    </FullscreenPortal>
  );
}
