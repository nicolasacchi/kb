// WAYS-SEEN - the line in a conversation where another session parts from this one, and the way to it. Several that
// part at one place are one line until the reader opens it. The words are `lib/sessionWays.ts`; it looks as the line
// where the conversation went back does (`ConvLeftBehind`).

import type { ReactElement } from "react";
import type { WayPoint } from "../../api/generated/WayPoint";
import { WayLink, useWayDoor } from "../../components/sessions/WaysLine";
import { dividerWords, otherWaysWords, wayName, type WayLine } from "../../lib/sessionWays";
import { keepFocus } from "./ConvText";

/** This conversation is where the terminal went on after kb took it back. */
const isEarlier = (p: WayPoint): boolean => p.origin && p.way.kind === "back" && p.way.by === "you";

function One({ point }: { point: WayPoint }): ReactElement {
  const door = useWayDoor(point.way);
  return (
    <p className="kb-convview__leftline" data-testid="convview-way">
      <span className="kb-convview__lefttext" dir="auto">
        {dividerWords(point)}
      </span>
      {door === null ? null : (
        <WayLink door={door} className="kb-convview__leftbtn" testId="convview-way-open" label={isEarlier(point) ? undefined : `Open ${wayName(point.way) ?? "the other way"}`}>
          {isEarlier(point) ? "Earlier way" : "Open"}
        </WayLink>
      )}
    </p>
  );
}

export function ConvWayLine({ line, open, onShow }: { line: WayLine; open: boolean; onShow(key: string, from: HTMLElement): void }): ReactElement {
  const from = line.points.filter((p) => p.origin);
  const others = line.points.filter((p) => !p.origin);
  const many = others.length > 1;
  return (
    <div className="kb-convview__left" data-testid="convview-ways" {...(many && open ? { "data-open": "" } : {})}>
      {from.map((p, i) => (
        <One key={`from:${i}`} point={p} />
      ))}
      {many ? (
        <p className="kb-convview__leftline">
          <span className="kb-convview__lefttext">{otherWaysWords(others.length)}</span>
          <button
            type="button"
            className="kb-convview__leftbtn"
            data-testid="convview-ways-show"
            data-fold-key={line.key}
            aria-expanded={open}
            aria-label={open ? "Hide the other ways" : "Show the other ways"}
            onMouseDown={keepFocus}
            onClick={(e) => onShow(line.key, e.currentTarget)}
          >
            {open ? "Hide" : "Show"}
          </button>
        </p>
      ) : null}
      {!many || open ? others.map((p, i) => <One key={`${p.way.session_id ?? p.way.term ?? ""}:${i}`} point={p} />) : null}
    </div>
  );
}
