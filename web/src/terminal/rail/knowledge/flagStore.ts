// KNOWACT — which memories this tab has flagged, keyed `${kb}/${id}`. Lives in
// the Knowledge tab's component state (not persisted), so the same memory
// shows "Flagged" in every lane and a row that remounts keeps its chip.

import { useCallback, useMemo, useState } from "react";

export interface FlagStore {
  has: (key: string) => boolean;
  add: (key: string) => void;
}

export const flagKey = (kb: string, id: string): string => `${kb}/${id}`;

export function useFlagStore(): FlagStore {
  const [keys, setKeys] = useState<ReadonlySet<string>>(() => new Set());
  const add = useCallback((key: string) => {
    setKeys((prev) => (prev.has(key) ? prev : new Set(prev).add(key)));
  }, []);
  return useMemo(() => ({ has: (key: string) => keys.has(key), add }), [keys, add]);
}
