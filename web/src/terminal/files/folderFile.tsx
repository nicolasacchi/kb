// A file of the terminal's folder, opened from For you, from Changes or from the whole project: what can be done with
// it is the same everywhere. Put on the prompt, Keep in kb, Download, and Open in kb-code behind "More".

import { useCallback, useState, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { invalidateNow } from "../../api/eventRefresh";
import type { KeepAnswer } from "../../api/generated/KeepAnswer";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { knownIdentity } from "../../hooks/useArtifactHost";
import { artifactHref } from "../../lib/artifactHref";
import { toast } from "../../lib/toast";
import { useTermRail } from "../rail/context";
import { useCodeDoor, type CodeDoor } from "./codeDoor";
import { displayName } from "./displayName";
import { runnerFile, type OpenFile } from "./fileOpen";
import { absPath } from "./filesApi";
import { keepFile, keepMessage, keepRefusal, notKept } from "./keepApi";
import { KEPT_KEY, readKeepIndexPref, writeKeepIndexPref } from "./keptApi";
import { PasteButton } from "./railShared";

function KeepQuestion({ onIndex }: { onIndex: (on: boolean) => void }): ReactElement {
  const [on, setOn] = useState(readKeepIndexPref);
  return (
    <>
      <p>kb makes a copy of it. The file itself stays where it is.</p>
      <label className="kb-filesrail__check">
        <input
          type="checkbox"
          checked={on}
          data-testid="files-keep-index"
          onChange={(e) => {
            setOn(e.target.checked);
            onIndex(e.target.checked);
          }}
        />
        Make its text searchable in kb. Known secrets are taken out, but look first.
      </label>
    </>
  );
}

/** Keep in kb. It asks once, because it takes a file of the project. Afterwards it is the way to the copy. */
export function KeepButton({ termId, root, path, name, bytes, icon = false }: { termId: string; root: "cwd" | "up"; path: string; name: string; bytes: number; icon?: boolean }): ReactElement | null {
  const confirm = useConfirmOptional();
  const qc = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [kept, setKept] = useState<KeepAnswer | null>(null);
  const files = knownIdentity()?.terminal?.files;
  if (files === null || confirm === null) return null;
  const said = displayName(name);
  const keep = async (): Promise<void> => {
    let index = readKeepIndexPref();
    if (!(await confirm({ title: `Keep ${said} in kb?`, body: <KeepQuestion onIndex={(on) => (index = on)} />, confirmLabel: "Keep in kb", danger: false }))) return;
    writeKeepIndexPref(index);
    const refusal = keepRefusal({ bytes });
    if (refusal !== null) {
      toast.err(`${said}: ${refusal}`);
      return;
    }
    setBusy(true);
    try {
      const a = await keepFile(termId, { root, path, index });
      const problem = notKept(a.kb);
      if (problem !== null) toast.err(`${said}: ${problem}`);
      else {
        toast.ok(a.kb.created === false ? `${said} is in kb already.` : `${said} is kept in kb.`);
        setKept(a);
      }
      invalidateNow(qc, { queryKey: KEPT_KEY });
    } catch (e) {
      toast.err(`${said}: ${keepMessage(e)}`);
    } finally {
      setBusy(false);
    }
  };
  const page = kept?.kb.stub_rel;
  if (page && files?.kb) {
    return (
      <a className={icon ? "kb-rlist__act" : "kb-panel__btn"} data-act="kept-open" href={artifactHref(files.kb, page)} target="_blank" rel="noreferrer noopener" aria-label={`Page of ${said} in kb`} title="Page in kb">
        {icon ? <Icon.Doc aria-hidden="true" /> : "Page in kb"}
      </a>
    );
  }
  return (
    <button type="button" className={icon ? "kb-rlist__act" : "kb-panel__btn"} data-act="keep" disabled={busy} aria-label={icon ? `Keep ${said} in kb` : undefined} title={icon ? "Keep in kb" : undefined} onClick={() => void keep()}>
      {icon ? <Icon.Bookmark aria-hidden="true" /> : "Keep in kb"}
    </button>
  );
}

export function CodeLink({ door, path }: { door: CodeDoor; path: string }): ReactElement {
  return (
    <a className="kb-panel__btn" data-act="kb-code" href={door.href(path)} target="_blank" rel="noreferrer noopener" title={door.note ?? undefined}>
      Open in kb-code{door.note === null ? "" : ` (${door.note})`}
    </a>
  );
}

export type FolderFileOf = (path: string, of: { name: string; bytes: number | null; shown?: string }) => OpenFile;

/** Makes the file to open of a path below the terminal's folder. */
export function useFolderFile(on = true): FolderFileOf {
  const { termId, cwd } = useTermRail();
  const door = useCodeDoor(on);
  return useCallback(
    (path, { name, bytes, shown }) => ({
      ...runnerFile(termId, "cwd", path, { name, bytes: bytes ?? 0, shown }),
      put: (done) => (
        <>
          {cwd === undefined ? null : <PasteButton key={`put ${path}`} termId={termId} text={absPath(cwd, path)} onDone={done} />}
          <KeepButton key={`keep ${path}`} termId={termId} root="cwd" path={path} name={name} bytes={bytes ?? 0} />
        </>
      ),
      more: door === null ? undefined : () => <CodeLink door={door} path={path} />,
    }),
    [termId, cwd, door],
  );
}
