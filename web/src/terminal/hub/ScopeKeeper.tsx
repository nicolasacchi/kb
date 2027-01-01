// WINDOWS: the title of a window that is about one project or group begins with its name, and counts its own terminals
// only. Mounted once in the app. The choice is read from the address, never from what this tab remembers (#33): a page
// that names none has today's title. Draws nothing.

import { useEffect, useMemo, type ReactElement } from "react";
import { useIdentity } from "../../hooks/useArtifactHost";
import { setWindowTitle } from "../../hooks/useDocumentTitle";
import { useTermAttention } from "../notify/attention";
import { scopeRows } from "./scope";
import { useScope, type Scope } from "./scopeHere";
import { useScopeFacts } from "./useScopeFacts";
import { useSwitchRows } from "./useSwitchRows";

export function ScopeKeeper(): ReactElement | null {
  const scope = useScope();
  const identity = useIdentity();
  return scope === null || identity?.terminal_admitted !== true ? null : <Titled scope={scope} />;
}

function Titled({ scope }: { scope: Scope }): null {
  const rows = useSwitchRows();
  const inside = useMemo(() => scopeRows(rows, scope), [rows, scope]);
  const marks = useTermAttention();
  const { name } = useScopeFacts(scope, inside);
  const count = inside.filter((r) => marks[r.term.id]?.asks === true || marks[r.term.id]?.finishedUnseen === true).length;
  useEffect(() => setWindowTitle(name === null ? null : { name, count }), [name, count]);
  // Only on the way out: between two changes the title never loses the name.
  useEffect(() => () => setWindowTitle(null), []);
  return null;
}
