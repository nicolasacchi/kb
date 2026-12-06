// CVLOOK - a diff body: one span per line, coloured by its kind. The lines are joined
// with real "\n" text nodes so the element's textContent equals the source text.

import { Fragment, type ReactElement, type ReactNode } from "react";
import { diffLines } from "./convDiff";

export function ConvDiff({
  text,
  renderLine,
}: {
  text: string;
  /** How one line's text renders (find marks); defaults to the text itself. */
  renderLine?: (line: string, index: number) => ReactNode;
}): ReactElement {
  const lines = diffLines(text);
  return (
    <>
      {lines.map((l, i) => (
        <Fragment key={i}>
          {i > 0 ? "\n" : null}
          <span className={`kb-cvdiff__l kb-cvdiff__l--${l.kind}`}>{renderLine ? renderLine(l.text, i) : l.text}</span>
        </Fragment>
      ))}
    </>
  );
}
