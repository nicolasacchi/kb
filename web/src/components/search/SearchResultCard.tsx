import { memo } from "react";
import { Link } from "react-router-dom";
import type { SearchHit } from "../../api/client";
import { artifactHref } from "../../lib/artifactHref";
import { dekOf } from "../../lib/dek";
import { docWord, plainDay } from "../../lib/library";
import Marked from "./Marked";

export type SearchResultCardProps = {
  hit: SearchHit;
  kb: string;
  query: string;
  nowMs: number;
  /** Name the corpus: where the list holds more than one. */
  showCorpus?: boolean;
  /** Without the line of text, where a part shows only a few. */
  brief?: boolean;
  /** false: reached with the arrow keys, not with Tab (the list is one tab stop). */
  tabStop?: boolean;
  onOpen?: () => void;
};

// One document or memory that was found: its title, the sentence the words are in, and one quiet line. The whole row
// is one link; a real one, so ctrl-click and the middle button open a tab.
function SearchResultCard({ hit, kb, query, nowMs, showCorpus, brief, tabStop = true, onOpen }: SearchResultCardProps) {
  const title = hit.title || hit.source_relative;
  // The passage that matched; a hit found by its meaning alone has none, and then the document's own summary says it.
  const text = brief ? "" : hit.snippet || dekOf(hit.title, hit.summary);
  const word = docWord(hit, null);
  const changed = hit.mtime_unix ?? hit.indexed_at_unix;
  const day = plainDay(changed, nowMs);
  const cut = hit.source_relative.lastIndexOf("/");
  const folder = cut > 0 ? hit.source_relative.slice(0, cut) : "";
  return (
    <article className="kb-search-card">
      <h3 className="kb-search-card__title">
        <Link
          to={artifactHref(kb, hit.source_relative)}
          className="kb-search-card__link"
          aria-label={`Open ${title}`}
          title={hit.source_relative}
          tabIndex={tabStop ? undefined : -1}
          onClick={onOpen}
        >
          <Marked text={title} query={query} />
        </Link>
      </h3>
      {text && (
        <p className="kb-search-card__snippet">
          <Marked text={text} query={query} />
        </p>
      )}
      <p className="kb-search-card__facts">
        {word && (
          <span className="kb-lib__word" data-word={word.kind}>
            {word.word}
          </span>
        )}
        {day && <span>{day}</span>}
        {showCorpus && <span>{kb}</span>}
        {folder && !brief && <span className="kb-search-card__folder">{folder}</span>}
      </p>
    </article>
  );
}

export default memo(SearchResultCard);
