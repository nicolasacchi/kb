// Which place of the project the Changes tab shows: its name with the choice, and one line of what git says there.
// For another copy than the terminal's own folder its changed files follow; for its own the tab goes on with what the
// session saved. Drawn only where the project has other copies, or where one was chosen.

import { useState, type ReactElement, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import type { TermChangesAnswer } from "../../../api/generated/TermChangesAnswer";
import type { TermCopies } from "../../../api/generated/TermCopies";
import type { TermCopy } from "../../../api/generated/TermCopy";
import { failureWords, hasCommits, leftWords, STATUS_WORDS } from "../../changesview/changesApi";
import { CopyChoice } from "../../changesview/CopyChoice";
import { chooseCopy, placeName, placeWords } from "../../changesview/copies";
import { changesKey, changesOptions, useChanges } from "../../changesview/useChanges";
import { useSwitchRows } from "../../hub/useSwitchRows";
import { AskWayOut } from "../../owncopy/AskWayOut";
import type { ChangesBase } from "./diffApi";
import { CodeDoor } from "./CodeDoor";
import { DiffBody } from "./DiffBody";

/** So many files are listed at first. */
export const FILES_SHOWN = 20;

interface PlaceFilesProps {
  termId: string;
  copy: string;
  base: ChangesBase;
  data: TermChangesAnswer;
}

function PlaceFiles({ termId, copy, base, data }: PlaceFilesProps): ReactElement | null {
  const [open, setOpen] = useState<string | null>(null);
  const [all, setAll] = useState(false);
  const files = all ? data.files : data.files.slice(0, FILES_SHOWN);
  const left = leftWords(data);
  if (files.length === 0) return data.unnamed === 0 ? null : <p className="kb-chgrail__hint">What changed are files that are never shown: keys and .env files.</p>;
  return (
    <section className="kb-chgrail__section" data-testid="place-files">
      <h3 className="kb-panel__title">Changed files</h3>
      <ul className="kb-chgrail__list" role="list">
        {files.map((f, i) => {
          const id = `kb-placediff-${i}`;
          const plain = f.count !== undefined || f.binary;
          return (
            <li key={f.path} className="kb-chgrail__file" data-testid="place-file">
              {plain ? (
                <span className="kb-chgrail__name">{f.path}</span>
              ) : (
                <button
                  type="button"
                  className="kb-chgrail__name kb-chgrail__name--toggle"
                  aria-expanded={open === f.path}
                  aria-controls={id}
                  onClick={() => setOpen(open === f.path ? null : f.path)}
                >
                  <Icon.Chevron aria-hidden className={open === f.path ? "kb-chgrail__chev kb-chgrail__chev--open" : "kb-chgrail__chev"} />
                  {f.path}
                </button>
              )}
              <span className="kb-chgrail__chip">{STATUS_WORDS[f.status]}</span>
              {!plain && open === f.path ? <DiffBody termId={termId} path={f.path} id={id} listed={{ base, stamp: f.stamp, copy }} /> : null}
            </li>
          );
        })}
      </ul>
      {files.length < data.files.length ? (
        <button type="button" className="kb-chgrail__btn" onClick={() => setAll(true)}>
          Show all {data.files.length}
        </button>
      ) : null}
      {left.map((line) => (
        <p key={line} className="kb-chgrail__hint">
          {line}
        </p>
      ))}
    </section>
  );
}

/** The files of a copy that has commits: those and what is not committed, together. */
function BranchFiles({ termId, copy }: { termId: string; copy: string }): ReactElement {
  const q = useQuery<TermChangesAnswer>(changesOptions(termId, "branch", copy));
  if (q.isError || (q.data !== undefined && q.data.state !== "listed")) return <p className="kb-chgrail__hint">The files of this copy cannot be read now.</p>;
  if (q.data === undefined) return <p className="kb-chgrail__hint">Reading the files.</p>;
  return <PlaceFiles termId={termId} copy={copy} base="branch" data={q.data} />;
}

export interface PlaceBarProps {
  termId: string;
  copies: TermCopies | undefined;
  /** Null: the terminal's own folder. */
  chosen: TermCopy | null;
  onRefresh: () => void;
  children: ReactNode;
}

export function PlaceBar({ termId, copies, chosen, onRefresh, children }: PlaceBarProps): ReactElement {
  const qc = useQueryClient();
  const live = useSwitchRows().find((r) => r.term.id === termId)?.live;
  const copy = chosen?.id ?? null;
  const { query, newer, refresh } = useChanges(termId, "head", live, copy);
  const { data, isError } = query;
  const read = isError ? undefined : data;
  const again = (): void => {
    onRefresh();
    refresh();
    if (copy !== null) void qc.invalidateQueries({ queryKey: changesKey(termId, "branch", copy) });
  };

  let line: string;
  if (isError) line = failureWords(query.error, copy).title;
  else if (read === undefined) line = "Reading this folder.";
  else if (read.state === "runner-too-old") line = "Update kb-term on the host to see what changed here.";
  else if (read.state !== "listed") line = copy === null ? "This folder cannot be read now" : "This copy cannot be read now";
  else line = placeWords(read, copies, copy);
  const listed = read?.state === "listed" ? read : undefined;
  return (
    <>
      <section className="kb-chgrail__section" data-testid="changes-place">
        <CopyChoice copies={copies} copy={copy} name={chosen === null ? undefined : placeName(chosen)} onChoose={(c) => chooseCopy(termId, c)} />
        <p className="kb-chgrail__placeline" role="status" data-testid="changes-place-line">
          {line}
        </p>
        <button type="button" className="kb-chgrail__btn" data-testid="changes-place-refresh" disabled={query.isFetching} onClick={again}>
          {newer ? "The files changed: read them again" : "Read again"}
        </button>
        {copy === null && listed !== undefined ? <AskWayOut changes={listed} /> : null}
      </section>
      {children}
      <CodeDoor copies={copies} changes={listed} />
      {copy === null || listed === undefined ? null : hasCommits(listed) ? (
        <BranchFiles key={copy} termId={termId} copy={copy} />
      ) : (
        <PlaceFiles key={copy} termId={termId} copy={copy} base="head" data={listed} />
      )}
    </>
  );
}
