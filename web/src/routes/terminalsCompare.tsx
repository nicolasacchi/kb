// /terminals/_compare: the answers of several terminals next to each other, for a caller the terminal tier admits, as
// the Terminals page is.

import type { ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import { useIdentity } from "../hooks/useArtifactHost";
import { ComparePage } from "../terminal/compare/ComparePage";

export default function TerminalsCompareRoute(): ReactElement {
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
  return <ComparePage />;
}
