// The line an agent sent the operator (`kb tell`), on its terminal's row and on its card on To review, until he has
// looked at the terminal since.

import type { ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { timeAgo } from "../../lib/time";
import { useLookedAt } from "../looked";
import { toldSince } from "./toldModel";
import "./told.css";

interface ToldProps {
  live: LiveStatusRow | null;
  sid: string | null | undefined;
  /** Epoch milliseconds, the page's clock tick. */
  now: number;
  /** Shown to its end. Else one line, whose rest is in the tooltip: a touch screen has none. */
  whole: boolean;
}

export function Told({ live, sid, now, whole }: ToldProps): ReactElement | null {
  const told = toldSince(live, useLookedAt(sid));
  if (told === null) return null;
  return (
    <span className={`kb-told${whole ? " kb-told--whole" : ""}`} data-testid="told" title={whole ? undefined : told.text}>
      <Icon.Comment className="kb-told__mark" aria-hidden="true" />
      <span className="kb-told__line">
        <span className="kb-told__when">{`Told you ${timeAgo(told.at, now)}:`}</span> <bdi>{told.text}</bdi>
      </span>
    </span>
  );
}
