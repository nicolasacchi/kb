// "Save to kb": the small sheet that makes a note out of one answer. A dialog on the desktop, the shared Sheet on the
// phone, as the other prompts are (ConfirmModal).
//
// Nothing is written before Save is pressed, and nothing of the answer is stored or logged here. The daemon scrubs the
// title and the text for secrets before it writes the note (`scrub: true`): the live tail and new captures were scrubbed
// already, a capture from before that was not. When it hid something, the sheet stays open and says so.
//
// The layer goes to the end of the page, outside the reader and the terminal. React still hands its events to the
// components around it, where Escape closes the reader and a letter goes to the agent, so they stop at the layer.

import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState, type FormEvent, type ReactElement, type SyntheticEvent } from "react";
import { useNavigate } from "react-router-dom";
import { Sheet } from "@kb/ui/Sheet";
import { useKeyboardInset, useKeyboardOpen } from "@kb/ui/useKeyboardOpen";
import { createNote } from "../../../api/notes";
import { useKbs } from "../../../hooks/useKbs";
import { useSessionCard } from "../../../hooks/useSessionCard";
import { SaveInNote, SaveInOptions } from "../../../components/SaveIn";
import { artifactHref } from "../../../lib/artifactHref";
import { placeKey, useProjectHere, type ProjectHere } from "../../../lib/projectHere";
import { firstToOffer } from "../../../lib/saveIn";
import { toast } from "../../../lib/toast";
import { FullscreenPortal } from "../../FullscreenPortal";
import { defaultCorpus, markSaved, noteBody, noteCorpora, noteTitle, rememberCorpus, savedNote, tagList, type SavedNote } from "./saveNote";
import "./saveAnswer.css";

export interface AnswerToSave {
  /** The Markdown the agent wrote. */
  text: string;
  /** The turn's own id; null when it has none that will still name it later. */
  turnId: string | null;
  /** The turn's time as the transcript has it. */
  ts: string | null;
}

export interface SaveAnswerSheetProps {
  answer: AnswerToSave;
  sid: string;
  /** What the live row knows of the session; the session card says the rest. */
  liveName?: string;
  liveProject?: string;
  phone: boolean;
  onClose(): void;
}

const TITLE = "Save to kb";

const stop = (e: SyntheticEvent): void => e.stopPropagation();

export function SaveAnswerSheet(props: SaveAnswerSheetProps): ReactElement {
  return (
    <FullscreenPortal>
      <SaveForm {...props} />
    </FullscreenPortal>
  );
}

function SaveForm({ answer, sid, liveName, liveProject, phone, onClose }: SaveAnswerSheetProps): ReactElement {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const { card, loading: cardLoading } = useSessionCard(sid);
  const kbs = useKbs();
  const corpora = useMemo(() => noteCorpora(kbs.data ?? []), [kbs.data]);
  const project = liveProject ?? card?.summary.project_slug ?? "";
  const here = useProjectHere();
  // The page can be of another project than this answer: next to each other, two terminals are.
  const ofAnswer = (h: ProjectHere): ProjectHere =>
    h.place === placeKey({ kind: "session", id: sid }) || (project !== "" && h.project === project) ? h : { ...h, corpora: [] };
  const at = ofAnswer(here);
  // What it starts on is what was known when it opened: a later answer never changes where the text goes.
  const [opened] = useState(here);
  const [picked, setPicked] = useState<string | null>(null);
  // Which corpus is the right one is not known before the project is: the field waits for it.
  const kb = picked ?? (project === "" && cardLoading ? "" : defaultCorpus(corpora, project, firstToOffer(ofAnswer(opened))));
  const [title, setTitle] = useState(() => noteTitle(answer.text));
  const [tags, setTags] = useState("");
  const [before] = useState(() => savedNote(sid, answer.text));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** Saved, with something hidden: the sheet says so before it goes. */
  const [hidden, setHidden] = useState<(SavedNote & { count: number }) | null>(null);

  const dialog = useRef<HTMLDialogElement | null>(null);
  const layer = useRef<HTMLDivElement | null>(null);
  const titleField = useRef<HTMLInputElement | null>(null);
  const openButton = useRef<HTMLButtonElement | null>(null);
  const inFlight = useRef(false);
  const mounted = useRef(false);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useKeyboardInset(layer, phone);
  const keyboard = useKeyboardOpen();
  useEffect(() => {
    const field = document.activeElement;
    if (keyboard && layer.current?.contains(field)) field?.scrollIntoView?.({ block: "nearest" });
  }, [keyboard]);

  useEffect(() => {
    if (phone) return;
    const opener = document.activeElement as HTMLElement | null;
    const el = dialog.current;
    if (el && !el.open) {
      if (typeof el.showModal === "function") el.showModal();
      else el.setAttribute("open", "");
    }
    titleField.current?.focus();
    titleField.current?.select();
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

  // The form with the keyboard in it is gone then.
  useEffect(() => {
    if (hidden !== null) openButton.current?.focus();
  }, [hidden]);

  const openNote = (note: SavedNote): void => {
    void navigate(artifactHref(note.kb, note.path));
  };

  const save = async (): Promise<void> => {
    const name = title.trim();
    if (inFlight.current || kb === "" || name === "") return;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      const written = answer.ts === null ? Number.NaN : Date.parse(answer.ts);
      const made = await createNote(kb, {
        title: name,
        body_md: noteBody(answer.text, {
          sid,
          name: card?.summary.display_name || liveName || `session ${sid.slice(0, 8)}`,
          turnId: answer.turnId,
          when: Number.isNaN(written) ? new Date() : new Date(written),
        }),
        tags: tagList(tags),
        scrub: true,
      });
      const note = { kb, path: made.path };
      const count = made.redactions ?? 0;
      rememberCorpus(project, kb);
      markSaved(sid, answer.text, note);
      void queryClient.invalidateQueries({ queryKey: ["notes"] });
      if (count > 0 && mounted.current) {
        setHidden({ ...note, count });
        return;
      }
      // Closed while the note was being written: the toast says all of it.
      toast.ok(count > 0 ? `Saved to ${kb}. ${hiddenText(count)}` : `Saved to ${kb}`, { label: "Open", onClick: () => openNote(note) });
      if (mounted.current) onClose();
    } catch (e) {
      const why = e instanceof Error ? e.message : String(e);
      if (mounted.current) setError(`Could not save the note. ${why}`);
      else toast.err(`Could not save the note. ${why}`);
    } finally {
      inFlight.current = false;
      if (mounted.current) setBusy(false);
    }
  };

  const onSubmit = (e: FormEvent): void => {
    e.preventDefault();
    void save();
  };

  const noCorpus = kbs.isError ? "Could not read the corpora" : kbs.isPending || cardLoading ? "Loading" : "No corpus to save to";

  const body =
    hidden !== null ? (
      <div className="kb-saveans" data-testid="save-answer-hidden">
        <p className="kb-saveans__text" role="status" id="kb-save-answer-hidden">
          {`Saved to ${hidden.kb}. ${hiddenText(hidden.count)}`}
        </p>
        <div className="kb-saveans__actions">
          <button type="button" className="kb-saveans__btn" onClick={onClose}>
            Close
          </button>
          <button
            type="button"
            ref={openButton}
            className="kb-saveans__btn kb-saveans__btn--go"
            aria-describedby="kb-save-answer-hidden"
            onClick={() => {
              onClose();
              openNote(hidden);
            }}
          >
            Open
          </button>
        </div>
      </div>
    ) : (
      <form className="kb-saveans" data-testid="save-answer-form" onSubmit={onSubmit}>
        {before ? (
          <p className="kb-saveans__text kb-saveans__text--again" role="status" data-testid="save-answer-again">
            {`You saved this answer to ${before.kb} already. Saving it again makes a second note.`}
          </p>
        ) : null}
        <label className="kb-saveans__field">
          <span>Title</span>
          <input
            ref={titleField}
            type="text"
            data-testid="save-answer-title"
            value={title}
            autoComplete="off"
            enterKeyHint="done"
            onChange={(e) => setTitle(e.target.value)}
          />
        </label>
        <label className="kb-saveans__field">
          <span>Corpus</span>
          <select data-testid="save-answer-corpus" value={kb} onChange={(e) => setPicked(e.target.value)}>
            {kb === "" ? <option value="">{noCorpus}</option> : null}
            <SaveInOptions rows={corpora} at={at} />
          </select>
        </label>
        <SaveInNote kb={kb} at={at} className="kb-saveans__text" />
        <label className="kb-saveans__field">
          <span>Tags (optional, separated by commas)</span>
          <input
            type="text"
            data-testid="save-answer-tags"
            value={tags}
            autoComplete="off"
            autoCapitalize="off"
            enterKeyHint="done"
            onChange={(e) => setTags(e.target.value)}
          />
        </label>
        <p className="kb-saveans__text">Pictures and tool output are not copied. Passwords and keys that kb recognises are hidden.</p>
        {error !== null ? (
          <p className="kb-saveans__text kb-saveans__text--err" role="alert" data-testid="save-answer-error">
            {error}
          </p>
        ) : null}
        <div className="kb-saveans__actions">
          <button type="button" className="kb-saveans__btn" data-testid="save-answer-cancel" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            className="kb-saveans__btn kb-saveans__btn--go"
            data-testid="save-answer-save"
            disabled={busy || kb === "" || title.trim() === ""}
          >
            {busy ? "Saving" : before ? "Save again" : "Save"}
          </button>
        </div>
      </form>
    );

  return (
    <div
      ref={layer}
      className="kb-saveans__layer"
      onKeyDown={stop}
      onPaste={stop}
      onPointerDown={stop}
      onMouseDown={stop}
      onMouseUp={stop}
      onClick={stop}
      onTouchStart={stop}
      onTouchMove={stop}
      onTouchEnd={stop}
    >
      {phone ? (
        <Sheet
          open
          slim
          peek="fit"
          full="fit"
          detent="peek"
          // One height: a drag down closes it, a drag up changes nothing.
          onDetentChange={(d) => {
            if (d === "closed") onClose();
          }}
          onClose={onClose}
          title={TITLE}
          id="kb-save-answer-sheet"
        >
          {body}
        </Sheet>
      ) : (
        <dialog ref={dialog} className="kb-saveans__dialog" aria-labelledby="kb-save-answer-title" data-testid="save-answer-dialog">
          <h2 id="kb-save-answer-title" className="kb-saveans__title">
            {TITLE}
          </h2>
          {body}
        </dialog>
      )}
    </div>
  );
}

function hiddenText(count: number): string {
  return `${count === 1 ? "1 password or key was" : `${count} passwords or keys were`} hidden in the note.`;
}
