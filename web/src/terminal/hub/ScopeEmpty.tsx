// WINDOWS: the Terminals page of a window whose project or group has no terminal. It says so and what can be done; the
// window's choice never changes by itself.

import { useState, type ReactElement } from "react";
import { useNavigate } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { StateCard, type StateAction } from "@kb/ui/StateCard";
import { toast } from "../../lib/toast";
import { changeGroup, groupRefusal } from "../groups/groupMoves";
import { appScope, type Scope } from "./scopeHere";
import { HUB_PATH, buildHubUrl } from "./termHub";
import type { ScopeFacts } from "./useScopeFacts";

export function ScopeEmpty({ scope, facts, onNew }: { scope: Scope; facts: ScopeFacts; onNew: () => void }): ReactElement {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const [busy, setBusy] = useState(false);
  const { name, state } = facts;
  // An app of one group shows that one: everything is in kb itself.
  const everywhere = (): void => (appScope() === null ? void navigate(buildHubUrl({ scope: null })) : window.location.assign(HUB_PATH));
  const everything: StateAction = { label: "Show everything", key: "everything", onClick: everywhere };
  const reopen = (): void => {
    if (busy || !("group" in scope)) return;
    setBusy(true);
    changeGroup(qc, scope.group, { open: true })
      .catch((e: unknown) => toast.err(`Not opened: ${groupRefusal(e)}`))
      .finally(() => setBusy(false));
  };
  const card =
    state === "gone" ? (
      <StateCard kind="empty" title="This group is not here." actions={[everything]} />
    ) : state === "closed" ? (
      <StateCard kind="empty" title={`The group ${name ?? ""} is closed.`} actions={[{ label: "Open it again", key: "reopen", onClick: reopen }, everything]} />
    ) : (
      <StateCard
        kind="empty"
        title={name === null ? "No terminals in this window." : `No terminals in ${name}.`}
        actions={[{ label: "New session", key: "new", onClick: onNew }, everything]}
      />
    );
  return (
    <div data-testid="hub-scope-empty" data-state={state}>
      {card}
    </div>
  );
}
