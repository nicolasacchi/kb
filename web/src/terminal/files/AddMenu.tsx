// "Add" of the list "You sent": a file, a text or link, a file kb kept before, and one tick for all of them. It opens
// in its place, over nothing. Everything that is added goes on the prompt, never with Enter, and one line says so.

import { useEffect, useRef, type ReactElement } from "react";
import { useDraft } from "../drafts";
import { AddTextSection } from "./AddTextSection";
import { keepsFiles, useRailUpload, useSearchable, writeSearchable } from "./useRailUpload";

/** What is open under the button. */
export type Adding = "menu" | "text" | null;

export function AddMenu({ termId, adding, setAdding, onFromKb }: { termId: string; adding: Adding; setAdding: (next: Adding) => void; onFromKb: () => void }): ReactElement {
  const upload = useRailUpload();
  const searchable = useSearchable();
  const [text] = useDraft(termId, "file-text");
  const keeps = keepsFiles();
  const input = useRef<HTMLInputElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (adding === "menu") menu.current?.querySelector("button")?.focus();
  }, [adding]);
  const close = (): void => {
    setAdding(null);
    button.current?.focus();
  };
  return (
    <div
      className="kb-filesrail__addbox"
      onKeyDown={(e) => {
        if (e.key !== "Escape" || adding === null) return;
        e.preventDefault();
        e.stopPropagation();
        close();
      }}
    >
      <button ref={button} type="button" className="kb-panel__btn kb-panel__btn--main kb-filesrail__add" data-testid="files-add" aria-expanded={adding !== null} onClick={() => setAdding(adding === null ? "menu" : null)}>
        Add
      </button>
      <input
        ref={input}
        type="file"
        multiple
        hidden
        data-testid="files-input"
        onChange={(e) => {
          const files = Array.from(e.target.files ?? []);
          e.target.value = "";
          if (files.length === 0) return;
          setAdding(null);
          void upload(files);
        }}
      />
      {adding === "menu" ? (
        <div className="kb-filesrail__menu" role="group" aria-label="Add" data-testid="files-add-menu" ref={menu}>
          <button type="button" className="kb-filesrail__item" data-act="add-file" onClick={() => input.current?.click()}>
            File
          </button>
          <button type="button" className="kb-filesrail__item" data-act="add-text" onClick={() => setAdding("text")}>
            Text or link
          </button>
          {keeps ? (
            <>
              <button
                type="button"
                className="kb-filesrail__item"
                data-act="add-kb"
                onClick={() => {
                  // Closed first: the layer gives the focus back to Add.
                  close();
                  onFromKb();
                }}
              >
                From kb
              </button>
              <label className="kb-filesrail__check">
                <input type="checkbox" checked={searchable} data-testid="files-index" onChange={(e) => writeSearchable(e.target.checked)} />
                Searchable in kb
              </label>
            </>
          ) : null}
        </div>
      ) : null}
      {adding === "text" ? (
        <AddTextSection
          termId={termId}
          onClose={(sent) => {
            if (sent) setAdding(null);
            else close();
          }}
        />
      ) : null}
      {adding === null ? (
        <>
          <p className="kb-panel__hint">Goes on the prompt. You press Enter.</p>
          {text.trim() !== "" ? (
            <button type="button" className="kb-panel__btn kb-panel__btn--quiet" data-act="unfinished" onClick={() => setAdding("text")}>
              Unfinished text
            </button>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
