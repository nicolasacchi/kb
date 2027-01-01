// KNOW2 - the form of the Knowledge tab, in the place of its lists: a new memory, or one that takes the place of an
// old one. It says who will get the memory before it is saved. The unsent text waits in `drafts.ts`.
//
//   * The sentence is the first one of the text until he writes his own.
//   * A correction keeps what the old one had (who gets it, its pin, its tags): the server takes it over.
//   * A guessed session is never written into a memory.

import { useEffect, useId, useRef, useState, type FormEvent, type KeyboardEvent, type ReactElement } from "react";
import { deriveMemoryTitle } from "../../../api/client";
import type { MemoryRead } from "../../../api/generated/MemoryRead";
import { toast } from "../../../lib/toast";
import { useDraft, useSending } from "../../drafts";
import { useDesk } from "./desk";
import { firstSentence, memKey, placeText, type Memory } from "./knowledgeRows";
import { correctBody, rememberBody, rememberToKb, SUMMARY_MAX, type RememberTargetResult } from "./knowledgeWrite";

export interface Fix {
  old: MemoryRead;
  /** His words about what is right: they stand over the old text. */
  right: string;
}

/** The draft of a new memory; a tab that opens with one opens this form. */
export const NEW_TEXT = "remember";

/** `target` null: where it goes is not known yet. `takesFocus` false: the form came back with the tab, and he may be typing in the terminal. */
export function MemoryForm({ fix, start, target, takesFocus, onRetry, onSaved, onCancel }: { fix?: Fix; start: string; target: RememberTargetResult | "failed" | null; takesFocus: boolean; onRetry: () => void; onSaved: (m: Memory) => void; onCancel: () => void }): ReactElement {
  const desk = useDesk();
  const old = fix?.old;
  const name = old === undefined ? NEW_TEXT : `fix ${memKey(old)}`;
  const [draft, setDraft] = useDraft(desk.termId, name);
  const [own, setOwn] = useDraft(desk.termId, old === undefined ? "remember-summary" : `${name} sentence`);
  const [wrote, setWrote] = useState(draft !== "");
  const [named, setNamed] = useState(own !== "");
  const [busy, setBusy] = useSending(desk.termId, name);
  const field = useRef<HTMLTextAreaElement>(null);
  const uid = useId();

  const text = wrote ? draft : old === undefined ? start : [fix?.right ?? "", old.text].filter((t) => t !== "").join("\n");
  const first = firstSentence(text, SUMMARY_MAX);
  // The old sentence stands as long as the text begins as it did.
  const suggested = old !== undefined && old.about.sentence !== "" && first === firstSentence(old.text, SUMMARY_MAX) ? old.about.sentence : first;
  const sentence = named ? own : suggested;
  const changed = old === undefined || text.trim() !== old.text.trim();
  const where = old !== undefined || (target !== null && target !== "failed" && target.kind === "ok");
  const canSave = text.trim() !== "" && sentence.trim() !== "" && changed && where && !busy;

  const [takes] = useState(takesFocus);
  useEffect(() => {
    if (!takes) return;
    const el = field.current;
    el?.focus({ preventScroll: true });
    el?.setSelectionRange(0, 0);
    el?.closest("form")?.scrollIntoView?.({ block: "nearest" });
  }, [takes]);

  const drop = (): void => {
    setDraft("");
    setOwn("");
  };
  const save = async (): Promise<void> => {
    if (!canSave) return;
    setBusy(true);
    try {
      const said = { text, summary: sentence, sid: desk.sid };
      const title = deriveMemoryTitle(text.trim());
      if (old !== undefined) {
        const { id, path } = await rememberToKb(old.kb, correctBody({ ...said, old: old.id }));
        desk.correct(old, { kb: old.kb, id, title, source_relative: path });
        onSaved(old);
      } else if (target !== null && target !== "failed" && target.kind === "ok") {
        const { id, path } = await rememberToKb(target.kb, rememberBody({ ...said, target }));
        const place = target.project === undefined ? (desk.project ?? "") : "shared";
        const saved: Memory = { kb: target.kb, id, title, source_relative: path, text: text.trim(), found: { sentence: sentence.trim(), place, created: Date.now() / 1000, pinned: false, verdicts: [] } };
        desk.add(saved);
        onSaved(saved);
      }
      desk.say("Saved");
      // What he wrote meanwhile stays.
      setDraft((now) => (now === draft ? "" : now));
      setOwn((now) => (now === own ? "" : now));
    } catch (e) {
      toast.err(e instanceof Error ? e.message : "Could not save the memory");
    } finally {
      setBusy(false);
    }
  };
  const onSubmit = (e: FormEvent): void => {
    e.preventDefault();
    void save();
  };
  const onKey = (e: KeyboardEvent): void => {
    if (e.key !== "Enter" || !(e.ctrlKey || e.metaKey)) return;
    e.preventDefault();
    void save();
  };

  let line: ReactElement;
  if (old !== undefined) {
    const place = placeText({ kb: old.kb, id: old.id, about: old.about });
    line = (
      <p className="kb-know__note" data-testid="kn-target">
        For {place}, as before. It takes the place of the old one.
      </p>
    );
  } else if (target === "failed") {
    line = (
      <p className="kb-know__line" role="alert" data-testid="kn-target">
        <span>Could not read where it goes.</span>
        <button type="button" className="kb-panel__btn kb-panel__btn--quiet" onClick={onRetry}>
          Try again
        </button>
      </p>
    );
  } else {
    line = (
      <p className="kb-know__note" data-testid="kn-target">
        {target === null ? "Loading" : target.kind === "ok" ? target.caption : target.reason}
      </p>
    );
  }

  return (
    <form className="kb-know__form" data-testid="kn-form" aria-labelledby={`${uid}-h`} onSubmit={onSubmit} onKeyDown={onKey}>
      <h3 id={`${uid}-h`}>{old === undefined ? "New memory" : "Correct it"}</h3>
      <label htmlFor={`${uid}-t`}>Memory</label>
      <textarea
        ref={field}
        id={`${uid}-t`}
        className="kb-panel__field"
        data-testid="kn-form-text"
        rows={old === undefined ? 5 : 10}
        value={text}
        onChange={(e) => {
          setWrote(true);
          setDraft(e.target.value);
        }}
      />
      <label htmlFor={`${uid}-s`}>One sentence</label>
      <input
        id={`${uid}-s`}
        type="text"
        className="kb-panel__field"
        data-testid="kn-form-sentence"
        maxLength={SUMMARY_MAX}
        value={sentence}
        onChange={(e) => {
          setNamed(true);
          setOwn(e.target.value);
        }}
      />
      {line}
      <div className="kb-know__ways">
        <button type="submit" className="kb-panel__btn kb-panel__btn--main" data-act="save" disabled={!canSave}>
          {busy ? "Saving" : "Save"}
        </button>
        <button
          type="button"
          className="kb-panel__btn"
          data-act="cancel"
          onClick={() => {
            drop();
            onCancel();
          }}
        >
          Cancel
        </button>
      </div>
    </form>
  );
}
