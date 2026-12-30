// FILELINK — "Add link or text" in the Files tab: paste a URL or a block of
// text, name it, and save it as a small text file through the EXISTING upload
// queue (`enqueueFiles` -> POST /api/terms/{id}/files). A URL is stored as
// TEXT: it is never fetched, resolved, previewed or turned into an anchor. The
// queue rows under Upload show the result (and its kb keep status).

import { useQueryClient } from "@tanstack/react-query";
import { useId, useState, type ReactElement } from "react";
import { useDraft } from "../drafts";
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
  const [saved, setSaved] = useState(false);
  const id = useId();
  const suggested = defaultName(content);
  const name = typed !== "" || emptied ? typed : suggested;
  const payload = payloadOf(content);
  const size = byteLength(payload);
  const blank = content.trim() === "";
  const over = size > FILE_MAX_BYTES;
  const save = (): void => {
    if (blank || over) return;
    const file = new File([payload], normaliseName(name, suggested), { type: "text/plain" });
    void enqueueFiles(termId, [file], index, qc);
    setContent("");
    setTyped("");
    setEmptied(false);
    setSaved(true);
  };
  return (
    <section className="kb-filesrail__section" aria-labelledby={`${id}-h`} data-testid="files-addtext">
      <h3 className="kb-filesrail__h" id={`${id}-h`}>
        Add link or text
      </h3>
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
          setSaved(false);
        }}
      />
      <p className="kb-filesrail__hint" id={`${id}-d`}>
        Stored as a text file, never opened or fetched. A copy also lands in the session's uploads.{" "}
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
          setSaved(false);
        }}
      />
      <label className="kb-filesrail__check" htmlFor={`${id}-i`}>
        <input id={`${id}-i`} type="checkbox" checked={index} data-testid="addtext-index" onChange={(e) => setIndex(e.target.checked)} />
        Index content in kb
      </label>
      <p className="kb-filesrail__hint">Indexed text is searchable in kb unless you untick this. See Kept in kb below once saved. If kb is not configured the Upload row says "Not kept in kb: not-configured".</p>
      <div className="kb-filesrail__tools">
        <button type="button" className="kb-filesrail__btn" data-testid="addtext-save" disabled={blank || over} onClick={save}>
          Save to kb
        </button>
        {saved ? (
          <span className="kb-filesrail__meta" role="status" data-testid="addtext-status">
            Saved
          </span>
        ) : null}
      </div>
    </section>
  );
}
