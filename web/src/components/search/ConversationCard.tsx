import { Link } from "react-router-dom";
import type { RecollectSessionOut } from "../../api/generated/RecollectSessionOut";
import { plainDay } from "../../lib/library";
import { conversationLine } from "../../lib/searchParts";
import { sessionTurnUrl } from "../../lib/sessionsUrl";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { ContinueInTerminal } from "../ContinueInTerminal";
import Marked from "./Marked";

/** The page of a conversation that was found. */
export const conversationHref = (s: RecollectSessionOut): string => sessionTurnUrl(s.session_id, null);

// One conversation that was found, whatever its tool: its name, the text the words are in, one quiet line. The row
// leads to the conversation's page; beside it stands the one way to go on with it (components/ContinueInTerminal.tsx:
// "Open terminal" when it runs in one, else "Go on"; nothing for a caller without terminals).
export default function ConversationCard({
  session: s,
  query,
  nowMs,
  tabStop = true,
  onOpen,
}: {
  session: RecollectSessionOut;
  query: string;
  nowMs: number;
  tabStop?: boolean;
  onOpen?: () => void;
}) {
  const line = conversationLine(s, query);
  const facts = [s.project ?? s.folder, launchHarnessLabel(s.harness), plainDay(s.started_at, nowMs)].filter(Boolean);
  return (
    <article className="kb-search-card kb-search-card--talk" data-testid="search-conversation">
      <h3 className="kb-search-card__title">
        <Link
          to={conversationHref(s)}
          className="kb-search-card__link"
          aria-label={`Open the conversation ${s.display_name}`}
          tabIndex={tabStop ? undefined : -1}
          onClick={onOpen}
        >
          <Marked text={s.display_name} query={query} />
        </Link>
      </h3>
      {line && (
        <p className="kb-search-card__snippet">
          <Marked text={line} query={query} />
        </p>
      )}
      <p className="kb-search-card__facts">
        {facts.map((f, i) => (
          <span key={i}>{f}</span>
        ))}
        {/* The text above is then the helper's, not this conversation's. */}
        {s.helper_name && <span className="kb-search-card__folder">found in its helper {s.helper_name}</span>}
      </p>
      <ContinueInTerminal
        session={{ session_id: s.session_id }}
        className="kb-lib__btn kb-search-card__go"
        tabIndex={tabStop ? undefined : -1}
        onClick={onOpen}
      />
    </article>
  );
}
