// /terminals/_ideas: what was proposed for each project, for a caller the terminal tier admits, as the Terminals page is.

import type { ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import { useIdentity } from "../hooks/useArtifactHost";
import { IdeasPage } from "../terminal/ideas/IdeasPage";

export default function TerminalsIdeasRoute(): ReactElement {
  const identity = useIdentity();
  if (identity === null) return <StateCard kind="loading" title="Loading terminals" />;
  if (identity.terminal_admitted !== true) {
    return (
      <StateCard
        kind="refused"
        title="Terminals are not enabled"
        reason="This daemon does not admit terminal access for this caller."
      />
    );
  }
  return <IdeasPage />;
}
