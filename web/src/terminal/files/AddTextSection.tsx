// FILELINK — "Add link or text", a fold of the Files tab: paste a URL or a block of
// text, name it, and save it as a small text file through the EXISTING upload
// queue (`enqueueFiles` -> POST /api/terms/{id}/files). A URL is stored as
// TEXT: it is never fetched, resolved, previewed or turned into an anchor. The
// form says "Saved" once the file is stored, and keeps the text when it is not.

import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState, type ReactElement } from "react";
import { useDraft, useSending } from "../drafts";
import { FILE_CAP_MESSAGE, FILE_MAX_BYTES } from "./filesApi";
import { byteLength, defaultName, normaliseName, payloadOf } from "./linkModel";
import { enqueueFiles } from "./uploadRunner";
import { fmtBytes } from "./railShared";

export function AddTextSection({ termId }: { termId: string }): ReactElement {
  const qc = useQueryClient();
  const [content, setContent] = useDraft(termId, "file-text");
  // The name typed; without one the suggestion stands, unless the reader has just emptied the field to type.
  const [typed, setTyped] = useDraft(termId, "file-name");
  const [emptied, setEmptied] = useState(false);
  const [index, setIndex] = useState(true);
  // It outlives the form: one that comes back before the answer cannot be saved twice.
  const [saving, setSaving] = useSending(termId, "file-text");
  const [said, setSaid] = useState<"Saved" | "Not saved" | null>(null);
  const alive = useRef(true);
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
    void enqueueFiles(termId, [file], index, qc).then(({ done }) => {
      setSaving(false);
      const stored = done.length === 1;
      if (stored) {
        // What was typed meanwhile is another text, and its name goes with it.
        let kept = "";
        setContent((now) => (kept = now === content ? "" : now));
        if (kept === "") setTyped((now) => (now === typed ? "" : now));
      }
      if (!alive.current) return;
      if (stored) setEmptied(false);
      setSaid(stored ? "Saved" : "Not saved");
    });
  };
  return (
    <section className="kb-filesrail__section" aria-label="Add link or text" data-testid="files-addtext">
      <p className="kb-filesrail__hint" id={`${id}-tl`}>
        Link or text
      </p>
      <textarea
        aria-labelledby={`${id}-tl`}
        className="kb-filesrail__input kb-filesrail__textarea"
        rows={4}
        value={content}
        data-testid="addtext-content"
        aria-describedby={`${id}-d`}
        onChange={(e) => {
          setContent(e.target.value);
          setSaid(null);
        }}
      />
      <p className="kb-filesrail__hint" id={`${id}-d`}>
        Saved as a text file attached to this terminal; a link is never opened.{" "}
        <span data-testid="addtext-bytes">{fmtBytes(size)}</span>
      </p>
      {over ? (
        <p className="kb-filesrail__err" role="alert" data-testid="addtext-over">
          {FILE_CAP_MESSAGE}
        </p>
      ) : null}
      <p className="kb-filesrail__hint" id={`${id}-nl`}>
        File name
      </p>
      <input
        aria-labelledby={`${id}-nl`}
        className="kb-filesrail__input"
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
      <label className="kb-filesrail__check" htmlFor={`${id}-i`}>
        <input id={`${id}-i`} type="checkbox" checked={index} data-testid="addtext-index" onChange={(e) => setIndex(e.target.checked)} />
        Make the text searchable in kb
      </label>
      <div className="kb-filesrail__tools">
        <button type="button" className="kb-filesrail__btn" data-testid="addtext-save" disabled={blank || over || saving} onClick={save}>
          Save to kb
        </button>
        {saving || said !== null ? (
          <span className="kb-filesrail__meta" role="status" data-testid="addtext-status">
            {saving ? "Saving" : said}
          </span>
        ) : null}
      </div>
    </section>
  );
}
