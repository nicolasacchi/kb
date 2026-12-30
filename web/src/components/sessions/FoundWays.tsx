// WAYS-SEEN - the other sessions of a conversation that was found: one line each, with how it belongs to the first and
// its own text that the words are in. The order is the search's.

import type { ReactElement, ReactNode } from "react";
import { Link } from "react-router-dom";
import type { RecollectWay } from "../../api/generated/RecollectWay";
import type { FoundDoor } from "../../hooks/useFoundDoor";
import { plainMarkdown } from "../../lib/plainMarkdown";
import { foundWords } from "../../lib/sessionWays";
import { sessionTurnUrl } from "../../lib/sessionsUrl";
import "./ways.css";

export function FoundWays({
  ways,
  hit,
  door,
  tabStop = true,
  onOpen,
}: {
  ways: readonly RecollectWay[] | undefined;
  /** The text of a hit with the searched words marked. */
  hit: (text: string) => ReactNode;
  /** The link that leads back to these results (useFoundDoor). */
  door: (href: string) => FoundDoor;
  tabStop?: boolean;
  onOpen?: () => void;
}): ReactElement | null {
  if (ways === undefined || ways.length === 0) return null;
  return (
    <ul className="kb-ways__list kb-ways__found" data-testid="found-ways">
      {ways.map((w) => {
        const text = plainMarkdown(w.summary ?? "");
        const at = door(sessionTurnUrl(w.session_id, null));
        return (
          <li key={w.session_id} className="kb-ways__item" data-testid="found-way" data-session={w.session_id}>
            <Link
              className="kb-ways__open"
              to={at.to}
              state={at.state}
              tabIndex={tabStop ? undefined : -1}
              onClick={() => {
                at.onClick();
                onOpen?.();
              }}
              dir="auto"
            >
              {w.display_name}
            </Link>
            <span className="kb-ways__quiet" dir="auto">
              {foundWords(w)}
            </span>
            {text === "" ? null : (
              <span className="kb-ways__hit" dir="auto">
                {hit(text)}
              </span>
            )}
          </li>
        );
      })}
    </ul>
  );
}
