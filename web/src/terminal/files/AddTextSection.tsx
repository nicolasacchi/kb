// FILELINK — "Text or link" of the menu Add: paste an address or a block of text, name it, and it goes the way of every
// file that is added: into the terminal and on its prompt, never with Enter. An address is stored as TEXT: it is never
// fetched, resolved, previewed or turned into an anchor. What was typed stays until it is sent.

import { useEffect, useId, useRef, useState, type ReactElement } from "react";
import { useDraft, useSending } from "../drafts";
import { FILE_CAP_MESSAGE, FILE_MAX_BYTES } from "./filesApi";
import { byteLength, defaultName, normaliseName, payloadOf } from "./linkModel";
import { useRailUpload } from "./useRailUpload";
import { fmtBytes } from "./railShared";

export function AddTextSection({ termId, onClose }: { termId: string; /** `sent`: it is there. Otherwise the text waits. */ onClose: (sent: boolean) => void }): ReactElement {
  const upload = useRailUpload();
  const [content, setContent] = useDraft(termId, "file-text");
  // The name typed; without one the suggestion stands, unless the reader has just emptied the field to type.
  const [typed, setTyped] = useDraft(termId, "file-name");
  const [emptied, setEmptied] = useState(false);
  // It outlives the form: one that comes back before the answer cannot be saved twice.
  const [saving, setSaving] = useSending(termId, "file-text");
  const [said, setSaid] = useState<string | null>(null);
  const alive = useRef(true);
  const field = useRef<HTMLTextAreaElement>(null);
  useEffect(() => field.current?.focus(), []);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const id = useId();
  const suggested = defaultName(content);
  const name = typed !== "" || emptied ? typed : suggested;
  const payload = payloadOf(content);
  const size = byteLength(payload);
  const blank = content.trim() === "";
  const over = size > FILE_MAX_BYTES;
  const save = (): void => {
    if (blank || over || saving) return;
    const file = new File([payload], normaliseName(name, suggested), { type: "text/plain" });
    setSaving(true);
    setSaid(null);
    void upload([file]).then(({ uploaded }) => {
      setSaving(false);
      const stored = uploaded.length === 1;
      if (stored) {
        // What was typed meanwhile is another text, and its name goes with it.
        let kept = "";
        setContent((now) => (kept = now === content ? "" : now));
        if (kept === "") setTyped((now) => (now === typed ? "" : now));
      }
      if (!alive.current) return;
      if (stored) onClose(true);
      else setSaid("Not sent. Your text is still here.");
    });
  };
  return (
    <section className="kb-filesrail__menu" aria-label="Text or link" data-testid="files-addtext">
      <p className="kb-panel__hint" id={`${id}-tl`}>
        Text or link
      </p>
      <textarea
        ref={field}
        aria-labelledby={`${id}-tl`}
        className="kb-panel__field kb-filesrail__textarea"
        rows={4}
        value={content}
        data-testid="addtext-content"
        aria-describedby={`${id}-d`}
        onChange={(e) => {
          setContent(e.target.value);
          setSaid(null);
        }}
      />
      <p className="kb-panel__hint" id={`${id}-d`}>
        It goes to the terminal as a text file. A link is never opened.{" "}
        <span data-testid="addtext-bytes">{fmtBytes(size)}</span>
      </p>
      {over ? (
        <p className="kb-panel__err" role="alert" data-testid="addtext-over">
          {FILE_CAP_MESSAGE}
        </p>
      ) : null}
      <p className="kb-panel__hint" id={`${id}-nl`}>
        File name
      </p>
      <input
        aria-labelledby={`${id}-nl`}
        className="kb-panel__field"
        type="text"
        value={name}
        maxLength={200}
        autoCapitalize="off"
        autoCorrect="off"
        spellCheck={false}
        data-testid="addtext-name"
        onChange={(e) => {
          setTyped(e.target.value);
          setEmptied(e.target.value === "");
          setSaid(null);
        }}
      />
      <div className="kb-panel__tools">
        <button type="button" className="kb-panel__btn kb-panel__btn--main" data-testid="addtext-save" disabled={blank || over || saving} onClick={save}>
          Add
        </button>
        <button type="button" className="kb-panel__btn" data-testid="addtext-close" onClick={() => onClose(false)}>
          Close
        </button>
        {saving || said !== null ? (
          <span className="kb-panel__meta" role="status" data-testid="addtext-status">
            {saving ? "Sending" : said}
          </span>
        ) : null}
      </div>
    </section>
  );
}
