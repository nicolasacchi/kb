// "Rename" for a session: one field for its name, and the way back to the automatic one while it has a name of yours.
// The session page and the rows of the Worklog open it. The name is the session's, so it stays when its terminal is
// gone; a terminal's own Rename on the Terminals page names the same thing.

import { useState, type ReactElement } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { InlineNameField } from "@kb/ui/InlineNameField";
import { fetchSessionName, giveSessionName } from "../api/sessionName";
import { SmallWindow } from "../terminal/groups/MoveToGroup";
import { groupRefusal } from "../terminal/groups/groupMoves";
import { cleanLabel, MAX_LABEL_CHARS } from "../terminal/hub/termPrefs";

export const RENAME_LABEL = "Rename";

export interface RenameSessionProps {
  sid: string;
  /** What it is called on the page. */
  title: string;
  onClose: () => void;
}

function nameIssue(name: string): string | null {
  if (Array.from(name).length > MAX_LABEL_CHARS) return `Use at most ${MAX_LABEL_CHARS} characters.`;
  return cleanLabel(name) === "" ? "Use letters, numbers or signs." : null;
}

function RenameBody({ sid, title, leave }: Omit<RenameSessionProps, "onClose"> & { leave: () => void }): ReactElement {
  const qc = useQueryClient();
  // A page shows a name and not who made it, so it is asked.
  const asked = useQuery({
    queryKey: ["session-name", sid] as const,
    queryFn: ({ signal }) => fetchSessionName(sid, signal),
    staleTime: 0,
    gcTime: 0,
  });
  const given = asked.data;
  const [typed, setTyped] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async (name: string): Promise<void> => {
    if (busy) return;
    if (name === given) {
      leave();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await giveSessionName(qc, sid, name);
      leave();
    } catch (e) {
      setError(`Not renamed. ${groupRefusal(e)}`);
      setBusy(false);
    }
  };

  return (
    <div className="kb-groupmove" data-testid="session-rename-body">
      <p className="kb-groupmove__text">
        <bdi>{title}</bdi>
      </p>
      <InlineNameField
        label="Name of the session"
        placeholder="Your name for it"
        className="kb-groupmove__field"
        value={typed ?? given ?? ""}
        onChange={setTyped}
        validate={nameIssue}
        onConfirm={(name) => void save(name)}
        onCancel={leave}
      />
      {given == null ? null : (
        <button type="button" className="kb-groupmove__close" data-testid="session-name-back" disabled={busy} onClick={() => void save("")}>
          Use the automatic name
        </button>
      )}
      {asked.isError && error === null ? (
        <p role="alert" className="kb-groupmove__text kb-groupmove__text--err" data-testid="session-name-unread">
          kb could not read the name it has now. You can still give it one.
        </p>
      ) : null}
      {error !== null ? (
        <p role="alert" className="kb-groupmove__text kb-groupmove__text--err" data-testid="session-rename-error">
          {error}
        </p>
      ) : null}
    </div>
  );
}

export function RenameSession({ sid, title, onClose }: RenameSessionProps): ReactElement {
  return (
    <SmallWindow title={RENAME_LABEL} sheetId="kb-rename-sheet" testId="session-rename" onClose={onClose}>
      {(leave) => <RenameBody sid={sid} title={title} leave={leave} />}
    </SmallWindow>
  );
}
