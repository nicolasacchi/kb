// What a terminal uses of the machine, at the head of its row's sheet on a phone (a pointer has it on the peek card).
// It reads what the strip's poll brought and asks nothing itself; with nothing to say it draws nothing.

import type { ReactElement } from "react";
import { useNowTick } from "../../hooks/useNowTick";
import { loadFacts } from "./loadModel";
import { useHostLoad } from "./usePause";
import "./pause.css";

export function RowLoad({ id }: { id: string }): ReactElement | null {
  const facts = loadFacts(useHostLoad(useNowTick(10_000)), id);
  if (facts === null) return null;
  return (
    <p className="kb-hubsheet__head kb-pause__rowload" data-testid="hub-row-load">
      {facts}
    </p>
  );
}
