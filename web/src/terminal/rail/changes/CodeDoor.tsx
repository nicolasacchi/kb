// The door to kb-code in the Changes tab: the comparison of the branch of the place that is shown with the main one. It is
// there only when the branch has commits of its own and the main folder is declared in a corpus's `code_repos`; otherwise
// nothing is. It is an address, and kb asks kb-code nothing.

import type { ReactElement } from "react";
import { useQuery } from "@tanstack/react-query";
import type { TermChangesAnswer } from "../../../api/generated/TermChangesAnswer";
import type { TermCopies } from "../../../api/generated/TermCopies";
import { useKbs } from "../../../hooks/useKbs";
import { codeCompareUrl } from "../../../lib/codeLensUrl";
import { hasCommits } from "../../changesview/changesApi";
import { changesOptions } from "../../changesview/useChanges";
import { declaredRepo } from "../../convview/codeReaderRoots";

const mainFolder = (copies: TermCopies | undefined): string | undefined => copies?.copies.find((c) => c.main)?.folder;

/** `changes`: what is not committed in the place, with the place itself. */
export function CodeDoor({ copies, changes }: { copies: TermCopies | undefined; changes: TermChangesAnswer | undefined }): ReactElement | null {
  const kbs = useKbs().data;
  const at = changes?.place;
  if (changes?.state !== "listed" || !at || at.branch === null || at.compare_with === undefined || !hasCommits(changes)) return null;
  const to = declaredRepo(kbs, [at.folder, mainFolder(copies)]);
  if (to === null) return null;
  const more = changes.files.length > 0 || changes.more > 0 || changes.unnamed > 0 || changes.truncated;
  return (
    <>
      <a
        className="kb-chgrail__btn"
        data-testid="changes-code-door"
        title={`Compare ${at.branch} with ${at.compare_with}`}
        href={codeCompareUrl(to.codeUrl, to.repo, at.compare_with, at.branch)}
        target="_blank"
        rel="noreferrer"
      >
        Open in kb-code
      </a>
      {more ? <p className="kb-chgrail__hint">kb-code shows the commits, not the files that are not committed.</p> : null}
    </>
  );
}

/** The same for a project without other copies. Its folder is read for this alone, so only when kb-code has it. */
export function OwnCodeDoor({ termId, copies }: { termId: string; copies: TermCopies | undefined }): ReactElement | null {
  const kbs = useKbs().data;
  const own = copies?.copies.find((c) => c.own);
  const on = own !== undefined && own.branch !== null && declaredRepo(kbs, [own.folder, mainFolder(copies)]) !== null;
  const { data, isError } = useQuery<TermChangesAnswer>({ ...changesOptions(termId, "head", null), enabled: on });
  return on && !isError ? <CodeDoor copies={copies} changes={data} /> : null;
}
