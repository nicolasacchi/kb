// A message of a helper that has no page of its own, on top of the page of the conversation it worked for (TALKPLACE).
// Claude Code keeps what a helper said only inside the capture of its conversation, so a line of a helper that a search
// found leads here: `?agent=<id>#t-<id>` (`lib/sessionsUrl.ts`).
//
// The message with the words marked, and what stands before and after it. On a phone those two are behind one button.
// All of it is somebody's content: text nodes only.

import { useId, useState, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { subagentTurnsKey, useSubagentTurns } from "../../hooks/useSubagentTurns";
import type { Said } from "../../lib/foundPlace";
import { cutAtMarks, helperMessage, shownPart, type Around, type HelperMessage } from "../../lib/helperSaid";

const FAILED = "What this helper said could not be read.";
const NO_HELPER = "This helper is not in the saved conversation.";
const NOT_SAVED = "What this helper said was not saved.";
const CUT = "This message was cut when the conversation was saved.";
const GONE = "This message is not in the saved conversation.";

function heading(message: HelperMessage | null, name: string | undefined): string {
  const helper = name ? `helper ${name}` : "a helper";
  if (message?.asked) return `Asked of ${helper}`;
  if (message?.tool) return `From a tool of ${helper}`;
  return `Said by ${helper}`;
}

function Beside({ what }: { what: Around | null }): ReactElement | null {
  if (what === null) return null;
  return (
    <p className="kb-said__beside" data-testid="helper-said-beside" dir="auto">
      <span className="kb-said__who">{what.asked ? "Asked: " : "Helper: "}</span>
      {what.text}
    </p>
  );
}

function Message({ message, phone }: { message: HelperMessage; phone: boolean }): ReactElement {
  const [whole, setWhole] = useState(false);
  const [around, setAround] = useState(!phone);
  const { text, marks, before, after } = message;
  const part = shownPart(text, marks);
  const cut = part[0] > 0 || part[1] < text.length;
  const [from, to] = whole ? [0, text.length] : part;
  return (
    <>
      {around ? <Beside what={before} /> : null}
      <blockquote className="kb-said__text" data-testid="helper-said-text" dir="auto">
        {from > 0 ? "… " : null}
        {cutAtMarks(text, marks, [from, to]).map((p, i) =>
          p.on ? (
            <mark key={i} className="kb-said__mark">
              {p.text}
            </mark>
          ) : (
            p.text
          ),
        )}
        {to < text.length ? " …" : null}
      </blockquote>
      {around ? <Beside what={after} /> : null}
      {(cut && !whole) || (!around && (before !== null || after !== null)) ? (
        <p className="kb-said__more">
          {cut && !whole ? (
            <button type="button" className="kb-sp__more" data-testid="helper-said-whole" onClick={() => setWhole(true)}>
              Show the whole message
            </button>
          ) : null}
          {!around && (before !== null || after !== null) ? (
            <button type="button" className="kb-sp__more" data-testid="helper-said-around" onClick={() => setAround(true)}>
              Show what is around it
            </button>
          ) : null}
        </p>
      ) : null}
    </>
  );
}

export function HelperSaid({
  sid,
  agent,
  turn,
  said,
  phone,
}: {
  /** The conversation whose capture has the helper's text. */
  sid: string;
  /** The helper's id in it. */
  agent: string;
  turn: string | null;
  /** What the result said of it; absent when the page was opened by its address. */
  said: Said | undefined;
  phone: boolean;
}): ReactElement {
  const title = useId();
  const client = useQueryClient();
  const { value, failed } = useSubagentTurns(sid, agent, true);
  const turns = value?.windows.flatMap((w) => w.turns) ?? [];
  const found = helperMessage(turns, turn, said);
  const message = found !== null && found.text !== "" ? found : null;

  let body: ReactElement;
  if (failed) {
    body = (
      <p className="kb-said__note" role="alert" data-testid="helper-said-note">
        {FAILED}{" "}
        <button type="button" className="kb-sp__more" onClick={() => void client.invalidateQueries({ queryKey: subagentTurnsKey(sid, agent) })}>
          Try again
        </button>
      </p>
    );
  } else if (value === undefined) {
    body = <LoadingRows rows={2} rowHeight="var(--row-h, 44px)" label="Loading the message" />;
  } else if (message !== null) {
    body = <Message message={message} phone={phone} />;
  } else {
    body = (
      <>
        {said?.line ? (
          <blockquote className="kb-said__text" data-testid="helper-said-text" dir="auto">
            {said.line}
          </blockquote>
        ) : null}
        <p className="kb-said__note" role="status" data-testid="helper-said-note">
          {!value.found ? NO_HELPER : !value.available ? NOT_SAVED : value.truncated ? CUT : GONE}
        </p>
      </>
    );
  }
  return (
    <section className="kb-said" aria-labelledby={title} data-testid="helper-said">
      <h2 className="kb-said__title" id={title} dir="auto">
        {heading(message, said?.helper)}
      </h2>
      {body}
    </section>
  );
}
