// WINDOWS: changing what this window is about, from the page of a terminal or from the Terminals page. The open terminal
// stays when it belongs to the new choice, and so does the one beside it; else the last terminal of that choice opens,
// or its list. It is an entry of its own in the history, so Back undoes it, and it carries no way back to the list it
// came from: Close would lead to a page of the old choice.

import { useCallback } from "react";
import { useNavigate } from "react-router-dom";
import { askFocus, dropFocusIntent, typesInTerminal } from "../focusIntent";
import { splitPage, withPane } from "../split/splitPage";
import { splitUrl } from "../split/splitModel";
import { scopeRows } from "./scope";
import { scopeKey, useScope, type Scope } from "./scopeHere";
import { buildHubUrl, type HubFilter, type HubRow } from "./termHub";
import { lastInside } from "./useOpenLast";

/** `currentId`: the active terminal of the page; null on the Terminals page, which stays a list with its `filter`. */
export function useChooseScope(rows: HubRow[], currentId: string | null, filter?: HubFilter): (scope: Scope | null) => void {
  const navigate = useNavigate();
  const now = scopeKey(useScope());
  return useCallback(
    (scope) => {
      const key = scopeKey(scope);
      if (key === now) return;
      if (currentId === null) return void navigate(buildHubUrl({ scope, filter }));
      const inside = scopeRows(rows, scope);
      if (inside.some((r) => r.term.id === currentId)) {
        const page = splitPage();
        return void navigate(splitUrl(page?.ids ?? [currentId], scope), page === null ? undefined : { state: withPane(null, currentId) });
      }
      const last = lastInside(key, inside);
      // The keyboard was in the terminal that goes: it comes along, as with the keys that switch. Else it stays.
      if (last !== null && typesInTerminal()) askFocus(last);
      else dropFocusIntent();
      void navigate(buildHubUrl({ scope, id: last }));
    },
    [navigate, now, rows, currentId, filter],
  );
}
