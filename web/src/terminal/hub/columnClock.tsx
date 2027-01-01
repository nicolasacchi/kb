// The clock of the left column: it holds the time, and only the elapsed times on the rows read it. The list under it
// is handed through as it is, so a tick draws those few words and no row.

import { createContext, useContext, type ReactElement, type ReactNode } from "react";
import { useNowTick } from "../../hooks/useNowTick";
import { RunAge } from "./RunBadge";

const NowContext = createContext<number | undefined>(undefined);

/** Around the list. `children` must be made outside of it: what keeps its identity is not drawn again. */
export function ColumnClock({ children }: { children: ReactNode }): ReactElement {
  return <NowContext.Provider value={useNowTick()}>{children}</NowContext.Provider>;
}

/** How long a terminal is in its state, by the column's clock. */
export function ColumnAge({ since }: { since: number | null }): ReactElement | null {
  return <RunAge since={since} now={useContext(NowContext)} />;
}
