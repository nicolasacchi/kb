import { useState } from "react";
import { Link } from "react-router-dom";
import type { FoundAbout } from "../../api/generated/FoundAbout";
import type { FoundConversation } from "../../api/generated/FoundConversation";
import type { FoundLine } from "../../api/generated/FoundLine";
import { useFoundDoor } from "../../hooks/useFoundDoor";
import { plainDay } from "../../lib/library";
import { foundLineUrl, sessionTurnUrl } from "../../lib/sessionsUrl";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { ContinueInTerminal } from "../ContinueInTerminal";
import Marked from "./Marked";

const WHO: Readonly<Record<FoundLine["who"], string>> = { you: "you", agent: "agent", helper: "helper", kb: "kb", tool: "tool" };
/** Who said a line. Text of a helper is never "you", also when it was asked of it. */
const saidBy = (l: FoundLine): string => {
  const who = l.helper ?? WHO[l.who] ?? l.who;
  return l.left_behind ? `${who} · left behind` : who;
};

type Card = {
  query: string;
  nowMs: number;
  tabStop?: boolean;
  onOpen?: () => void;
};

// One conversation that holds the words, whatever its tool: its name, the best line with who said it, one quiet line.
// The row opens the conversation at that line; each further line opens its own message. Beside it stands the one way to
// go on with it (components/ContinueInTerminal.tsx; nothing for a caller without terminals).
export default function ConversationCard({
  talk: t,
  lines = "all",
  query,
  nowMs,
  tabStop = true,
  onOpen,
}: Card & {
  talk: FoundConversation;
  /** `one`: only the best. `folded`: the others behind a button. */
  lines?: "one" | "folded" | "all";
}) {
  const door = useFoundDoor(query);
  const [unfolded, setUnfolded] = useState(false);
  const [best, ...further] = t.lines;
  const to = (l: FoundLine) => door(foundLineUrl(t.session_id, l), { line: l.text, helper: l.helper });
  const main = best ? to(best) : door(sessionTurnUrl(t.session_id, null));
  const day = plainDay(best?.at_unix ?? t.ended_unix, nowMs);
  const facts = [t.project, launchHarnessLabel(t.harness), day, t.helper_of ? "a helper" : null].filter(Boolean);
  const tab = tabStop ? undefined : -1;
  const shown = lines === "all" || (lines === "folded" && unfolded);
  return (
    <article className="kb-search-card kb-search-card--talk" data-testid="search-conversation">
      <h3 className="kb-search-card__title">
        <Link
          to={main.to}
          state={main.state}
          className="kb-search-card__link"
          aria-label={`Open the conversation ${t.title}`}
          tabIndex={tab}
          onClick={() => {
            main.onClick();
            onOpen?.();
          }}
        >
          <Marked text={t.title} query={query} />
        </Link>
      </h3>
      <p className="kb-search-card__snippet" dir="auto">
        {best ? (
          <>
            <span className="kb-search-card__who">{saidBy(best)}:</span> <Marked text={best.text} query={query} />
          </>
        ) : (
          "Not read in time. It may hold these words."
        )}
      </p>
      <p className="kb-search-card__facts">
        {facts.map((f, i) => (
          <span key={i}>{f}</span>
        ))}
      </p>
      {further.length > 0 && shown && (
        <ul className="kb-search-card__lines" aria-label={`More lines of ${t.title}`}>
          {further.map((l, i) => {
            const own = to(l);
            const said = plainDay(l.at_unix, nowMs);
            return (
              <li key={i}>
                <Link
                  to={own.to}
                  state={own.state}
                  className="kb-search-card__line"
                  tabIndex={tab}
                  dir="auto"
                  onClick={() => {
                    own.onClick();
                    onOpen?.();
                  }}
                >
                  <span className="kb-search-card__who">{saidBy(l)}:</span> <Marked text={l.text} query={query} />
                  {said !== day && <span className="kb-search-card__when"> {said}</span>}
                </Link>
              </li>
            );
          })}
        </ul>
      )}
      {further.length > 0 && lines === "folded" && !unfolded && (
        <button type="button" className="kb-search-card__unfold" tabIndex={tab} onClick={() => setUnfolded(true)}>
          {further.length === 1 ? "1 more line" : `${further.length} more lines`}
        </button>
      )}
      <ContinueInTerminal
        session={{ session_id: t.session_id }}
        className="kb-lib__btn kb-search-card__go"
        tabIndex={tab}
        onClick={onOpen}
      />
    </article>
  );
}

// A conversation about the same thing that does not hold the words, so no line of it can be opened: the text is of its
// summary, or of its helper's.
export function AboutCard({ about: a, query, nowMs, tabStop = true, onOpen }: Card & { about: FoundAbout }) {
  const door = useFoundDoor(query)(sessionTurnUrl(a.helper_session ?? a.session_id, null));
  const facts = [a.project, launchHarnessLabel(a.harness), plainDay(a.at_unix, nowMs)].filter(Boolean);
  return (
    <article className="kb-search-card" data-testid="search-about">
      <h3 className="kb-search-card__title">
        <Link
          to={door.to}
          state={door.state}
          className="kb-search-card__link"
          aria-label={`Open the conversation ${a.title}`}
          tabIndex={tabStop ? undefined : -1}
          onClick={() => {
            door.onClick();
            onOpen?.();
          }}
        >
          {a.title}
        </Link>
      </h3>
      {a.text && (
        <p className="kb-search-card__snippet" dir="auto">
          {a.helper && <span className="kb-search-card__who">{a.helper}: </span>}
          {a.text}
        </p>
      )}
      <p className="kb-search-card__facts">
        {facts.map((f, i) => (
          <span key={i}>{f}</span>
        ))}
      </p>
    </article>
  );
}
