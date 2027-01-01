// What was written in the terminal's folder and stands neither in the list above nor in "For you": one closed fold
// under what the session changed. Without a session, as in a shell, it is the list itself, open.
//
// It goes by the time of a file alone (the runner walks three levels from where the terminal started), so a git pull
// or another agent is in it too, and the line says so. A runner that is too old for it, or a terminal that does not
// run, has no fold: nothing here fails in front of him.

import { useMemo, useState, type ReactElement } from "react";
import { PanelFold } from "@kb/ui/SidePanel";
import { StateCard } from "@kb/ui/StateCard";
import type { FsRecentEntry } from "../../../api/generated/FsRecentEntry";
import type { MediaCacheOptions } from "../../gfx/media";
import { DriveError } from "../../phone/driveApi";
import { dirOf } from "../../files/agentRecentApi";
import { displayName } from "../../files/displayName";
import { FileRow } from "../../files/FileRow";
import { useFileOpen } from "../../files/fileOpen";
import { absPath, ERR_RUNNER_TOO_OLD } from "../../files/filesApi";
import { useFolderFile } from "../../files/folderFile";
import { folderPaths } from "../../files/forYou";
import { fmtBytes, PasteButton, RailClock, When } from "../../files/railShared";
import { useAgentRecent } from "../../files/useAgentRecent";
import { useForYou } from "../../files/useForYou";
import { useRunning } from "../../files/useRunning";
import { useTermRail } from "../context";
import { NewLine } from "../shared/ListSwitch";
import { useNewRows } from "../shared/seenRows";
import { ShortList } from "../shared/ShortList";

const pathOf = (e: FsRecentEntry): string => e.path;
const timeOf = (e: FsRecentEntry): number => e.mtime_unix * 1000;
const BY_TIME = "By time only: other programs too.";

export interface WrittenHereProps {
  /** Paths below the terminal's folder that stand above. */
  listed: ReadonlySet<string>;
  /** There is no session to list: this is the whole list, open. */
  alone?: boolean;
  /** What stands here when there is nothing to ask. Only read with `alone`. */
  fallback?: ReactElement;
  mediaOptions?: MediaCacheOptions;
}

/** The caller gives it a new `key` for another terminal. */
export function WrittenHere({ listed, alone = false, fallback, mediaOptions }: WrittenHereProps): ReactElement | null {
  const { termId, cwd } = useTermRail();
  const { running } = useRunning(termId);
  const q = useAgentRecent(termId, running);
  const [open, setOpen] = useState(false);
  const shown = alone || open;
  // What he looks at is measured against all of "For you": the end of a long conversation does not name its older files.
  const mine = useForYou(shown ? "whole" : "end").rows;
  const entries = q.data?.entries;
  const rest = useMemo(() => {
    if (entries === undefined || mine === undefined) return undefined;
    const there = folderPaths(mine);
    return entries.filter((e) => !listed.has(e.path) && !there.has(e.path));
  }, [entries, mine, listed]);
  const { rows, waiting, show } = useNewRows({ topic: "changes-written", termId, rows: rest, keyOf: pathOf, atOf: timeOf, shown });
  const opener = useFileOpen(mediaOptions);
  const fileOf = useFolderFile(shown);

  const tooOld = q.error instanceof DriveError && q.error.type === ERR_RUNNER_TOO_OLD;
  if (!running || tooOld) return alone ? (fallback ?? null) : null;
  if (!alone && !open && rows.length === 0) return null;

  const files = shown ? rows.map((e) => fileOf(e.path, { name: e.name, bytes: e.bytes })) : [];
  const items = files.map((file, i) => ({ e: rows[i], file }));
  const list = (
    <RailClock>
      <NewLine waiting={waiting} onShow={show}>
        {BY_TIME}
      </NewLine>
      <ShortList items={items} keyOf={({ e }) => e.path} testId="changes-written-list">
        {({ e, file }) => (
          <FileRow
            file={file}
            pictures={opener.pictures}
            testId="changes-written-row"
            sub={
              <>
                {dirOf(e.path) === "" ? "" : `${displayName(dirOf(e.path))}/ `}
                {fmtBytes(e.bytes)} <When unix={e.mtime_unix} />
              </>
            }
            onOpen={() => opener.open(file, files)}
          >
            {cwd === undefined ? null : <PasteButton termId={termId} text={absPath(cwd, e.path)} icon={{ name: e.name }} />}
          </FileRow>
        )}
      </ShortList>
      {q.data?.truncated ? <p className="kb-panel__hint">More files were written than are shown.</p> : null}
    </RailClock>
  );
  if (!alone) {
    return (
      <PanelFold title={`Also written here${rest === undefined && rows.length === 0 ? "" : ` (${rows.length}${q.data?.truncated ? "+" : ""})`}`} testId="changes-written" open={open} onOpen={setOpen}>
        {rows.length > 0 ? list : rest === undefined ? <StateCard kind="loading" size="inline" title="Looking for new files" /> : <p className="kb-rlist__empty">Nothing else was written here.</p>}
        {opener.layer}
      </PanelFold>
    );
  }
  let body: ReactElement = list;
  if (q.isError && q.data === undefined) body = <StateCard kind="degraded" size="inline" title="Could not read the list." actions={[{ label: "Try again", key: "retry", onClick: () => void q.refetch() }]} />;
  else if (rest === undefined) body = <StateCard kind="loading" size="inline" title="Looking for new files" />;
  else if (rows.length === 0) body = <StateCard kind="empty" size="inline" title="Nothing written yet." reason={BY_TIME} />;
  return (
    <section className="kb-chgrail__section" aria-labelledby="kb-changes-written" data-testid="changes-written">
      <h3 className="kb-panel__title" id="kb-changes-written">
        Written in this folder
      </h3>
      {body}
      {opener.layer}
    </section>
  );
}
