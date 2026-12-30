// RAILBOARD — the Board tab of the terminal's right panel: the PROJECT slate
// for the terminal's bound session. Open asks first (addressed-to-operator on
// top, answerable in place), then takes, warnings, the NOW line and this
// session's own posts. A read of the existing slate board projection, live
// through the `slate.updated` invalidation of ["slate", slug] (#23/#24: no
// stream and no timer here). Posts are data: every line renders as a text
// node, and `body` is never passed on (the slate page owns the long form).
// No xterm import (registerTabs.ts keeps this out of the terminal chunk).

import { useId, useMemo, useState, type FormEvent, type ReactElement } from "react";
import { Link } from "react-router-dom";
import { StateCard } from "@kb/ui/StateCard";
import type { SlateBoardCard } from "../../../api/slateTypes";
import SlateCard from "../../../components/slate/SlateCard";
import { SPA_PROV, useSlateBoard, useSlatePost } from "../../../hooks/useSlates";
import { toast } from "../../../lib/toast";
import { boardError, isNoBoard } from "../../../lib/boardWords";
import { foldedText } from "../../../lib/slateFolded";
import { orderCards } from "../../../lib/slateLanes";
import { usePhonePanel } from "../../../hooks/useIsMobile";
import { PresumedCaption } from "../../BindingChip";
import { useDraft, useSending } from "../../drafts";
import { useTermProject } from "../../useTermProject";
import { useTermRail } from "../context";
import { boardAsOf, flattenAsks, freshness, isOpenAsk, ownPostsDetailed, splitAsks } from "./boardRows";
import "./boardRail.css";

const MAX_ANSWER = 200;

/** Posts are data: the card never gets a body (it would render Markdown). */
const bare = (c: SlateBoardCard): SlateBoardCard => ({ ...c, body: null, has_sketch: false });

function AnswerForm({
  card,
  termId,
  field,
  takeFocus,
  onSubmit,
  onCancel,
}: {
  card: SlateBoardCard;
  termId: string;
  /** Where the unsent answer is kept (`drafts.ts`). */
  field: string;
  /** The reader opened the form just now: it is not one that came back with its text. */
  takeFocus: boolean;
  onSubmit: (line: string) => Promise<boolean>;
  onCancel: () => void;
}): ReactElement {
  const [line, setLine] = useDraft(termId, field);
  const [busy, setBusy] = useSending(termId, field);
  const id = useId();
  const canSubmit = line.trim().length > 0 && !busy;
  const cancel = (): void => {
    setLine("");
    onCancel();
  };
  const submit = async (e: FormEvent): Promise<void> => {
    e.preventDefault();
    if (!canSubmit) return;
    setBusy(true);
    try {
      if (await onSubmit(line.trim())) cancel();
    } finally {
      setBusy(false);
    }
  };
  return (
    <form className="kb-boardrail__form" data-testid="board-answer-form" onSubmit={(e) => void submit(e)}>
      <label className="kb-boardrail__label" htmlFor={id}>
        Answer to #{card.seq}
      </label>
      <input
        id={id}
        className="kb-boardrail__input"
        data-testid="board-answer-input"
        type="text"
        maxLength={MAX_ANSWER}
        value={line}
        autoFocus={takeFocus}
        onChange={(e) => setLine(e.target.value)}
      />
      <div className="kb-boardrail__formtools">
        <button type="submit" className="kb-boardrail__btn" data-testid="board-answer-send" disabled={!canSubmit}>
          Send answer
        </button>
        <button type="button" className="kb-boardrail__btn" data-testid="board-answer-cancel" onClick={cancel}>
          Cancel
        </button>
      </div>
    </form>
  );
}

function Section({
  id,
  title,
  cards,
  children,
}: {
  id: string;
  title: string;
  cards: readonly SlateBoardCard[];
  children: ReactElement | ReactElement[] | null;
}): ReactElement {
  return (
    <section className="kb-panel__section" data-testid={`board-sec-${id}`} aria-label={title}>
      <header className="kb-boardrail__sechead">
        <h3 className="kb-panel__title">{title}</h3>
        <span className="kb-boardrail__fresh" data-testid={`board-fresh-${id}`}>
          {freshness(cards)}
        </span>
      </header>
      {cards.length === 0 ? <p className="kb-boardrail__none">None</p> : <ul className="kb-panel__list" role="list">{children}</ul>}
    </section>
  );
}

export function BoardRail(): ReactElement {
  const { sid, harness, termId } = useTermRail();
  // BINDFIX: the project is the session card's (verified) or the terminal's own cwd (nothing
  // bound, no capture yet, or a presumed binding): never the hinted session's detail.
  const tp = useTermProject();
  const slug = tp.project ?? "";
  const { board, loading, error } = useSlateBoard(slug);
  const phone = usePhonePanel();
  // The ask being answered, by board and post: the same number is another post on another board.
  const [answering, setAnswering] = useDraft(termId, "board-ask");
  const [opened, setOpened] = useState<string | null>(null);
  const openAnswer = (ask: string): void => {
    setAnswering(ask);
    setOpened(ask);
  };
  const post = useSlatePost(slug, {
    // The rail never overrides a refusal: a friction prompt is shown as the toast it is.
    confirm: async (o) => {
      toast.err(o.body);
      return false;
    },
    toastErr: toast.err,
    toastInfo: toast.info,
  });

  const groups = useMemo(() => splitAsks(board?.sections.ask ?? []), [board]);
  const asks = useMemo(() => flattenAsks(groups), [groups]);
  // This session's posts need a captured session: none is read for S0 (no sid) or S1 (no capture yet).
  const showOwn = tp.state === "captured" && !tp.failed;
  const own = useMemo(() => (board && showOwn ? ownPostsDetailed(board, sid, harness) : []), [board, sid, harness, showOwn]);

  const wrap = (child: ReactElement): ReactElement => (
    <div className="kb-boardrail" data-testid="board-rail" data-phone={phone ? "1" : undefined}>
      {tp.presumed ? <PresumedCaption className="kb-boardrail__none" /> : null}
      {child}
    </div>
  );
  const empty = (title: string, reason?: string): ReactElement =>
    wrap(<StateCard kind="empty" size="inline" title={title} reason={reason} />);

  if (tp.loading) return wrap(<StateCard kind="loading" size="inline" title="Loading the session" />);
  // A genuine failure to read a captured session keeps its degraded card; "no capture yet" is not one.
  if (tp.failed && !tp.presumed && tp.state !== "none") {
    return wrap(<StateCard kind="degraded" size="inline" title="Could not load the session" reason="The board needs the session's project." />);
  }
  if (!slug) {
    return sid
      ? empty("No board for this project")
      : empty("No session linked yet", "This terminal has no session or project folder to show a board for yet.");
  }
  if (loading) return wrap(<StateCard kind="loading" size="inline" title="Loading the board" />);
  if (!board) {
    if (isNoBoard(error)) return empty("No board for this project", "Nothing has been posted to it yet.");
    return wrap(<StateCard kind="degraded" size="inline" title="Could not load the board" reason={error === null ? undefined : boardError(error)} />);
  }

  const sec = board.sections;
  // Only the kinds this tab lists: a section must not say "None" over folded posts.
  const folded = foldedText({ folded_found_idea: 0, folded_now: board.folded_now, folded_ask: board.folded_ask });
  const card = (c: SlateBoardCard, extra?: { onAnswer?: (c: SlateBoardCard) => void }): ReactElement => (
    <SlateCard card={bare(c)} mobile={phone} repo={slug} actions={extra} />
  );

  return wrap(
    <>
      <p className="kb-boardrail__asof" data-testid="board-asof">
        {boardAsOf(board)}
      </p>
      {folded ? (
        <p className="kb-boardrail__asof" data-testid="board-folded">
          {folded} folded. <Link to={`/slates/${encodeURIComponent(slug)}?older=1`}>Show them on the board</Link>
        </p>
      ) : null}
      <Section id="asks" title="Asks" cards={asks}>
        {asks.map((c) => {
          const open = isOpenAsk(c);
          const ask = `${slug}#${c.seq}`;
          return (
            <li
              key={c.seq}
              className={`kb-boardrail__item${open ? "" : " kb-boardrail__item--answered"}`}
              data-testid="board-ask"
              data-seq={c.seq}
              data-to={c.to ?? "any"}
              data-open={open ? "1" : "0"}
            >
              {card(c, open ? { onAnswer: () => openAnswer(ask) } : undefined)}
              {open && answering === ask ? (
                <AnswerForm
                  key={ask}
                  card={c}
                  termId={termId}
                  field={`board-answer ${ask}`}
                  takeFocus={opened === ask}
                  onCancel={() => setAnswering((now) => (now === ask ? "" : now))}
                  onSubmit={async (line) =>
                    (await post(
                      { kind: "answer", line, re: c.seq, ...(c.topic ? { topic: c.topic } : {}), prov: SPA_PROV },
                      { targetKind: "ask", holder: c.who.tag },
                    )) !== null
                  }
                />
              ) : null}
            </li>
          );
        })}
      </Section>
      <Section id="takes" title="Takes" cards={sec.take}>
        {orderCards(sec.take).map((c) => (
          <li key={c.seq} className="kb-boardrail__item" data-testid="board-take">
            {card(c)}
          </li>
        ))}
      </Section>
      <Section id="warnings" title="Warnings" cards={sec.warn}>
        {orderCards(sec.warn).map((c) => (
          <li key={c.seq} className="kb-boardrail__item" data-testid="board-warn">
            {card(c)}
          </li>
        ))}
      </Section>
      <Section id="now" title="Now" cards={sec.now}>
        {orderCards(sec.now).map((c) => (
          <li key={c.seq} className="kb-boardrail__item" data-testid="board-now">
            {card(c)}
          </li>
        ))}
      </Section>
      {tp.state === "captured" ? (
        <Section id="mine" title="This session's posts" cards={own.map((o) => o.card)}>
          {own.map(({ card: c, exact }) => (
            <li key={c.seq} className="kb-boardrail__item" data-testid="board-own">
              {card(c)}
              {exact ? null : (
                <p className="kb-panel__hint" data-testid="board-own-probable">
                  probably yours
                </p>
              )}
            </li>
          ))}
        </Section>
      ) : tp.state === "pending" ? (
        <section className="kb-panel__section" data-testid="board-sec-mine" aria-label="This session's posts">
          <header className="kb-boardrail__sechead">
            <h3 className="kb-panel__title">This session's posts</h3>
          </header>
          <p className="kb-boardrail__none" data-testid="board-mine-pending">
            Appears after the first capture
          </p>
        </section>
      ) : null}
    </>,
  );
}
