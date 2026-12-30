import { useState } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import SlateIcon from "./SlateIcon";
import { glyphForKind, authorChip, ageStep } from "../../lib/slateGlyphs";
import { ageLabel } from "./SlateCard";
import { seenChipFor, type NowRow } from "../../lib/slateLanes";
import type { SlateBoardCard } from "../../api/slateTypes";

// The full-width NOW band: one row per topic with its now line, then the
// WARN rows (§10 "Desktop"). `role="status"` — this is the one region whose
// content is "what would change your next action", so a change here should
// reach a screen-reader user without them going looking. It is sticky for the
// same reason, but only while it is short: every row is always drawn, and a
// band of a dozen rows that never scrolls away leaves no room for the board.
//
// A WARN never ages out (rules matrix "Warn lifetime": age is DISPLAYED and
// the board may fade it, but it never expires), so warn rows carry the same
// age step as everything else and are never dropped from this band.

/// The most rows the band may hold and still stay on screen.
const STICKY_ROWS = 4;

type Props = {
  /// The slate this board shows: the page's heading, and the way back to all.
  slug: string;
  /// Where the back arrow leads instead of all slates.
  back?: { to: string; label: string };
  rows: NowRow[];
  warns: SlateBoardCard[];
  /// The board was read. Until then an empty band says nothing: "no NOW line"
  /// would be a guess.
  ready?: boolean;
  /// The `j`/`k` cursor is on this post.
  focusedSeq?: number | null;
  /// The "post" button that opens the composer (§10 "Composer").
  onCompose?: () => void;
  onOpenHistory?: () => void;
  /// Topic filter chips — `?topic=` (the `t` key opens this).
  topics?: readonly string[];
  activeTopic?: string | null;
  onPickTopic?: (topic: string | null) => void;
  swimlanes?: boolean;
  onToggleSwimlanes?: () => void;
  closed?: boolean;
  /// Phone (<=860 px): one 44 px row of icon controls, the topic chips in a
  /// slim sheet, no swimlanes, no emoji.
  mobile?: boolean;
};

/// D27 (v0.42) — `seen by N`, hover-listing the sessions the daemon has
/// SERVED this post to (never "read": a cursor is attribution, D27). The
/// gate, the label and the hover all come from `slateLanes.seenChipFor`,
/// which `SlateCard` also calls.
function SeenChip({ card }: { card: SlateBoardCard }) {
  const seen = seenChipFor(card);
  if (!seen) return null;
  return (
    <span className="slate-card__seen slate-now__seen" title={seen.title}>
      {seen.label}
    </span>
  );
}

export default function NowBand({
  slug,
  back,
  rows,
  warns,
  ready = true,
  focusedSeq = null,
  onCompose,
  onOpenHistory,
  topics = [],
  activeTopic = null,
  onPickTopic,
  swimlanes = false,
  onToggleSwimlanes,
  closed = false,
  mobile = false,
}: Props) {
  const [topicsOpen, setTopicsOpen] = useState(false);
  const [detent, setDetent] = useState<Detent>("peek");

  const topicChips = (
    <div className="slate-now__topics" role="group" aria-label="Filter by topic">
      <button
        type="button"
        className={`slate-topic${activeTopic === null ? " is-on" : ""}`}
        aria-pressed={activeTopic === null}
        onClick={() => {
          onPickTopic?.(null);
          setTopicsOpen(false);
        }}
      >
        all
      </button>
      {topics.map((t) => (
        <button
          key={t}
          type="button"
          className={`slate-topic${activeTopic === t ? " is-on" : ""}`}
          aria-pressed={activeTopic === t}
          onClick={() => {
            onPickTopic?.(t);
            setTopicsOpen(false);
          }}
        >
          {t}
        </button>
      ))}
    </div>
  );

  const heading = (
    <>
      <Link
        className="slate-now__all"
        to={back?.to ?? "/slates"}
        aria-label={back?.label ?? "All slates"}
        title={back?.label ?? "All slates"}
      >
        <Icon.ArrowLeft aria-hidden="true" />
      </Link>
      <h1 className="slate-now__title" title={slug}>
        {slug}
      </h1>
    </>
  );

  /// One row of the band. The post reads first; who wrote it, when and in which
  /// topic follow it in words.
  const row = (card: SlateBoardCard, topic: string | null) => {
    const kind = glyphForKind(card.kind);
    return (
      <li
        key={card.seq}
        id={`slate-post-${card.seq}`}
        tabIndex={-1}
        className={`slate-now__row${card.kind === "warn" ? " slate-now__row--warn" : ""}${
          focusedSeq === card.seq ? " is-focused" : ""
        }`}
        data-age={ageStep(card.age_secs)}
      >
        <span className="slate-now__kind">
          {!mobile && <SlateIcon name={kind.icon} />}
          {kind.word}
        </span>
        {topic !== null && <span className="slate-now__lane">{topic}</span>}
        <span className="slate-now__seq">#{card.seq}</span>
        <span className="slate-now__line">{card.line}</span>
        <span className="slate-now__who">
          {authorChip(card.who)} · {ageLabel(card.age_secs)}
        </span>
        {/* D27 — the same chip the columns render, from the same helper, so
            the band and a HAND card can never disagree about who has been
            served what. The helper gives a WARN none: the digest gates on
            NOW/HAND/ASK, and the board follows it. */}
        <SeenChip card={card} />
      </li>
    );
  };

  const bar = mobile ? (
    <div className="slate-now__bar slate-now__bar--phone">
      {heading}
      {closed && <span className="slate-now__closed">closed</span>}
      <div className="slate-now__spacer" />
      {topics.length > 0 && onPickTopic && (
        <button
          type="button"
          className={`slate-now__act slate-now__act--cell${activeTopic !== null ? " is-on" : ""}`}
          data-act="topics"
          aria-label="Filter by topic"
          title="Filter by topic"
          aria-haspopup="dialog"
          onClick={() => {
            setDetent("peek");
            setTopicsOpen(true);
          }}
        >
          <Icon.Filter aria-hidden="true" />
        </button>
      )}
      {onOpenHistory && (
        <button
          type="button"
          className="slate-now__act slate-now__act--cell"
          data-act="history"
          aria-label="history"
          title="history"
          onClick={onOpenHistory}
        >
          <Icon.History aria-hidden="true" />
        </button>
      )}
      {onCompose && (
        <button
          type="button"
          className="slate-now__act slate-now__act--cell slate-now__act--primary"
          data-act="compose"
          aria-label="post"
          title="post"
          onClick={onCompose}
        >
          <Icon.Plus aria-hidden="true" />
        </button>
      )}
    </div>
  ) : (
      <div className="slate-now__bar">
        {heading}
        {closed && <span className="slate-now__closed">closed</span>}
        <div className="slate-now__spacer" />
        {topics.length > 0 && onPickTopic && topicChips}
        {onToggleSwimlanes && (
          <button
            type="button"
            className={`slate-now__act slate-now__act--icon${swimlanes ? " is-on" : ""}`}
            aria-pressed={swimlanes}
            aria-label="swimlanes"
            title="swimlanes"
            data-act="swimlanes"
            onClick={onToggleSwimlanes}
          >
            <Icon.Table aria-hidden="true" />
          </button>
        )}
        {onOpenHistory && (
          <button
            type="button"
            className="slate-now__act slate-now__act--icon"
            data-act="history"
            aria-label="history"
            title="history"
            onClick={onOpenHistory}
          >
            <Icon.History aria-hidden="true" />
          </button>
        )}
        {onCompose && (
          <button
            type="button"
            className="slate-now__act slate-now__act--primary"
            data-act="compose"
            onClick={onCompose}
          >
            <Icon.Plus aria-hidden="true" /> post
          </button>
        )}
      </div>
  );

  // The sheet sits OUTSIDE the sticky band: `.slate-now` is a stacking
  // context, so a fixed scrim inside it would sit under the board.
  return (
    <>
    <section
      className={`slate-now${rows.length + warns.length > STICKY_ROWS ? " slate-now--tall" : ""}`}
      role="status"
      aria-label="Now and warnings"
    >
      {bar}

      {rows.length === 0 && warns.length === 0 ? (
        ready && (
          <p className="slate-now__empty">
            No NOW line yet. Post one to say what is in flight.
          </p>
        )
      ) : (
        <ul className="slate-now__rows">
          {rows.map((r) => row(r.card, r.topic))}
          {warns.map((w) => row(w, w.topic ?? null))}
        </ul>
      )}
    </section>
      {mobile && (
      <Sheet
        open={topicsOpen}
        detent={detent}
        onDetentChange={setDetent}
        onClose={() => setTopicsOpen(false)}
        title="Filter by topic"
        titleHidden
        slim
        peek="fit"
        full="fit"
      >
        {topicChips}
      </Sheet>
      )}
    </>
  );
}
