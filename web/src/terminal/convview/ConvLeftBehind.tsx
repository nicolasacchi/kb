// WAYS-LEFT - the one line where a conversation went back: how many messages were left behind, and the button
// that shows them there. The same for every tool. What the agent wrote about them stands under it.

import type { ReactElement } from "react";
import { keepFocus } from "./ConvText";
import type { LeftLine } from "./leftBehind";

export function ConvLeftBehind({ line, onShow }: { line: LeftLine; onShow(line: LeftLine, from: HTMLElement): void }): ReactElement {
  return (
    <div className="kb-convview__left" data-testid="convview-left" {...(line.open ? { "data-open": "" } : {})}>
      <p className="kb-convview__leftline">
        <span className="kb-convview__lefttext">{line.text}</span>
        <button
          type="button"
          className="kb-convview__leftbtn"
          data-testid="convview-left-show"
          data-fold-key={line.key}
          aria-expanded={line.open}
          aria-label={line.open ? "Hide the messages that were left behind" : "Show the messages that were left behind"}
          onMouseDown={keepFocus}
          onClick={(e) => onShow(line, e.currentTarget)}
        >
          {line.open ? "Hide" : "Show"}
        </button>
      </p>
      {line.note !== null ? <p className="kb-convview__leftnote">{line.note}</p> : null}
    </div>
  );
}
