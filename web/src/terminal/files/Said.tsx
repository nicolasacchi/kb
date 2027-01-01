// What is said of the action of a moment ago, in a layer over the page: the page's own notes are behind it.

import type { ReactElement } from "react";
import { useToasts } from "../../lib/toast";
import "./said.css";

export function Said(): ReactElement {
  const last = useToasts().at(-1);
  return (
    <div className="kb-layersaid" role="status">
      {last === undefined ? null : <p data-kind={last.kind}>{last.msg}</p>}
    </div>
  );
}
