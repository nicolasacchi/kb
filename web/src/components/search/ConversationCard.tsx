import { useState } from "react";
import { Link } from "react-router-dom";
import type { FoundAbout } from "../../api/generated/FoundAbout";
import type { FoundConversation } from "../../api/generated/FoundConversation";
import type { FoundLine } from "../../api/generated/FoundLine";
import { useFoundDoor } from "../../hooks/useFoundDoor";
import { runFact } from "../../lib/foundRuns";
import { plainDay } from "../../lib/library";
import { foundWords } from "../../lib/sessionWays";
import { foundLineUrl, sessionTurnUrl } from "../../lib/sessionsUrl";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { ContinueInTerminal } from "../ContinueInTerminal";
import { FoundWays } from "../sessions/FoundWays";
import Marked from "./Marked";

const WHO: Readonly<Record<FoundLine["who"], string>> = {
  you: "you",
  agent: "agent",
  brief: "brief",
  helper: "helper",
  kb: "kb",
  tool: "tool",
};
/** Who said a line. Text of a helper is never "you", also when it was asked of it; nor is the brief of a run. */
const saidBy = (l: FoundLine): string => {
  const who = l.helper ?? WHO[l.who] ?? l.who;
  return l.left_behind ? `${who} · left behind` : who;
};

/** Said where only the name a person gave has the words. */
export const BY_NAME = "You gave it this name.";

type Card = {
  query: string;
  nowMs: number;
  tabStop?: boolean;
  onOpen?: () => void;
};

// One conversation that holds the words, whatever its tool: its name, the best line with who said it, one quiet line.
// The row opens the conversation at that line; each further line opens its own message. Its other ways stand under it,
// each with the lines that only it has. Beside it stands the one way to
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
  const facts = [t.project, launchHarnessLabel(t.harness), day, t.helper_of ? "a helper" : null, t.origin === undefined ? null : foundWords(t), runFact(t)].filter(Boolean);
  const tab = tabStop ? undefined : -1;
  const shown = lines === "all" || (lines === "folded" && unfolded);
  // What the button shows: its own further lines, and those of its other ways.
  const folded = (t.ways ?? []).reduce((n, w) => n + Math.max(0, w.lines.length - 1), further.length);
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
        ) : t.how === "name" ? (
          BY_NAME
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
      {folded > 0 && lines === "folded" && !unfolded && (
        <button type="button" className="kb-search-card__unfold" tabIndex={tab} onClick={() => setUnfolded(true)}>
          {folded === 1 ? "1 more line" : `${folded} more lines`}
        </button>
      )}
      {t.ways !== undefined && t.ways.length > 0 && (
        <ul className="kb-ways__list kb-ways__found" data-testid="found-ways" aria-label={`Other ways of ${t.title}`}>
          {t.ways.map((w) => (
            <OtherWay key={w.session_id} way={w} all={shown} query={query} tab={tab} door={door} onOpen={onOpen} />
          ))}
        </ul>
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

// Another way of the conversation above it: its name opens it at its best line, each line its own message.
function OtherWay({
  way: w,
  all,
  query,
  tab,
  door,
  onOpen,
}: {
  way: FoundConversation;
  all: boolean;
  query: string;
  tab: -1 | undefined;
  door: ReturnType<typeof useFoundDoor>;
  onOpen?: () => void;
}) {
  const to = (l: FoundLine) => door(foundLineUrl(w.session_id, l), { line: l.text, helper: l.helper });
  const link = (at: ReturnType<typeof door>) => ({
    to: at.to,
    state: at.state,
    tabIndex: tab,
    onClick: () => {
      at.onClick();
      onOpen?.();
    },
  });
  return (
    <li className="kb-ways__item" data-testid="found-way" data-session={w.session_id}>
      <Link className="kb-ways__open" dir="auto" {...link(w.lines.length > 0 ? to(w.lines[0]) : door(sessionTurnUrl(w.session_id, null)))}>
        <Marked text={w.title} query={query} />
      </Link>
      <span className="kb-ways__quiet" dir="auto">
        {foundWords(w)}
      </span>
      {w.lines.length === 0 && <span className="kb-ways__hit">Not read in time. It may hold these words.</span>}
      {(all ? w.lines : w.lines.slice(0, 1)).map((l, i) => (
        <Link key={i} className="kb-search-card__line kb-ways__hit" dir="auto" {...link(to(l))}>
          <span className="kb-search-card__who">{saidBy(l)}:</span> <Marked text={l.text} query={query} />
        </Link>
      ))}
    </li>
  );
}

// A conversation about the same thing that does not hold the words, so no line of it can be opened: the text is of its
// summary, or of its helper's.
export function AboutCard({ about: a, query, nowMs, tabStop = true, onOpen }: Card & { about: FoundAbout }) {
  const doorTo = useFoundDoor(query);
  const door = doorTo(sessionTurnUrl(a.helper_session ?? a.session_id, null));
  const facts = [a.project, launchHarnessLabel(a.harness), plainDay(a.at_unix, nowMs), a.origin === undefined ? null : foundWords(a), runFact(a)].filter(Boolean);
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
      <FoundWays ways={a.ways} hit={(text) => text} door={doorTo} tabStop={tabStop} onOpen={onOpen} />
    </article>
  );
}
