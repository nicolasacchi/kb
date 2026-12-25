import { memo, type CSSProperties, type ReactNode, type JSX } from "react";
import { Link } from "react-router-dom";
import type { SearchHit, SearchMode } from "../../api/client";
import { artifactHref } from "../../lib/artifactHref";
import { recordSearch } from "../../api/history";
import { dekOf } from "../../lib/dek";
import { pathToTags, relativeAge, tagColor } from "../../lib/derive";
import { Icon } from "@kb/ui/icons";
import TagPill from "../TagPill";
import ReadingChip from "../ReadingChip";
import type { Progress } from "../../hooks/useReadingProgress";
import { ScoreExplain, type ScoreTerm } from "../ScoreExplain";

// W1.search — Batch 1 (W1.C) widens the wire `Hit` with a query-time
// match snippet and the pre-fusion per-arm ranks (both 0-based, absent
// when that arm didn't run or didn't return the hit). This worktree
// doesn't yet have the regenerated bindings for those fields (see the
// phase brief's wire caveat) — intersected on locally until
// `web/src/api/generated/Hit.ts` catches up, then this type folds away.
type HitScoreExt = {
  snippet?: string | null;
  bm25_rank?: number | null;
  vec_rank?: number | null;
};

type Glyph = { I: (p: { className?: string }) => JSX.Element; n: number | null; what: string };

const count = (n: number, one: string): string => `${n} ${one}${n === 1 ? "" : "s"}`;

// What the document holds, against the wire Hit. Mirrors CapabilityGlyphs.glyphsFor
// (which is typed against the wider DocSummary); kept local so we read Hit
// fields directly rather than casting a Hit through DocSummary. `what` names the
// picture: on its own nobody can tell what it counts.
function glyphsForHit(h: SearchHit): Glyph[] {
  const items: Glyph[] = [];
  if (h.svg_count && h.svg_count > 0)
    items.push({ I: Icon.Spark, n: h.svg_count, what: count(h.svg_count, "drawing") });
  if (h.code_block_count && h.code_block_count > 0)
    items.push({ I: Icon.Code, n: h.code_block_count, what: count(h.code_block_count, "code block") });
  if (h.table_count && h.table_count > 0)
    items.push({ I: Icon.Table, n: h.table_count, what: count(h.table_count, "table") });
  if (h.has_canvas || h.has_form || h.has_animation || h.has_details || h.has_drag)
    items.push({ I: Icon.Spark, n: null, what: "interactive" });
  if (h.longread) items.push({ I: Icon.BookOpen, n: null, what: "long read" });
  return items.slice(0, 4);
}

/** "3d ago" for an age that says so; "just now" is already a sentence. */
function ago(unix: number | null | undefined): string {
  const age = relativeAge(unix);
  return age === "" ? "" : age === "now" ? "just now" : `${age} ago`;
}

// Wrap query terms (≥2 chars) in <mark> for a lightweight client-side
// snippet highlight over the server's doc summary. Dumb case-insensitive
// substring match — a visual aid, not a relevance signal (the server has no
// match-highlighted snippet; see plan).
function highlight(text: string, query: string): ReactNode {
  const terms = query
    .trim()
    .split(/\s+/)
    .filter((t) => t.length >= 2);
  if (terms.length === 0) return text;
  const escaped = terms.map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const re = new RegExp(`(${escaped.join("|")})`, "gi");
  const lower = new Set(terms.map((t) => t.toLowerCase()));
  return text.split(re).map((part, i) =>
    part && lower.has(part.toLowerCase()) ? (
      <mark key={i} className="kb-hl">
        {part}
      </mark>
    ) : (
      part
    ),
  );
}

function folderOf(rel: string): string {
  const i = rel.lastIndexOf("/");
  return i > 0 ? rel.slice(0, i) : "";
}

export type SearchResultCardProps = {
  hit: SearchHit;
  kb: string;
  query: string;
  // Result-set max score, to normalize the score bar (0..1). 0 hides it.
  scoreMax: number;
  // Reading progress: the furthest point (single-kb scope only; omitted federated).
  progress?: Progress;
  // Show the originating corpus name (federated scope).
  showCorpus?: boolean;
  // W1.search — search scorechip context: the mode this hit was ranked
  // under, and its 1-based position within the list it's rendered in
  // (client-side, always available — distinct from the wire's
  // bm25_rank/vec_rank, which are the per-arm ranks BEFORE RRF fusion).
  mode?: SearchMode;
  rank?: number;
  total?: number;
  // false: reached with the arrow keys, not with Tab (the list is one tab stop).
  tabStop?: boolean;
};

// Track F — a rich search result. Reuses the gallery card's visual
// vocabulary (accent spine, tag pills, capability glyphs, reading chip,
// relative age) over the wire Hit, plus search-only chrome: a relevance
// score bar and a query-term-highlighted snippet. The title is a real anchor, so
// cmd/ctrl/middle-click opens the artifact in a new tab natively;
// recordSearch fires the same H4 intent the popup does.
function SearchResultCard({
  hit,
  kb,
  query,
  scoreMax,
  progress,
  showCorpus,
  mode,
  rank,
  total,
  tabStop = true,
}: SearchResultCardProps) {
  const tags =
    hit.tags && hit.tags.length > 0 ? hit.tags : pathToTags(hit.path);
  const accentTag = tags[0];
  const accent = accentTag ? tagColor(accentTag) : "var(--accent)";
  // FS9 — last-opened recency from the server reading rollup (works in
  // federated scope, where `progress` is absent). Distinct from `age`
  // (modified); backs the "opened …" chip + the sort=opened axis.
  const openedAge = ago(hit.last_opened_unix);
  const glyphs = glyphsForHit(hit);
  const words = hit.word_count ?? 0;
  const folder = folderOf(hit.source_relative);
  const scorePct =
    hit.score != null && scoreMax > 0
      ? Math.max(0.04, Math.min(1, hit.score / scoreMax))
      : 0;
  // W1.search — match-passage vs. summary fallback (item 2), and the
  // score decomposition (item 3). See HitScoreExt above.
  const ext = hit as SearchHit & HitScoreExt;
  const isMatchSnippet = !!ext.snippet;
  const snippetText = ext.snippet || dekOf(hit.title, hit.summary);
  const scoreTerms: ScoreTerm[] = [];
  // 0-based on the wire; display 1-based, matching the human-readable
  // "rank #N of M" footnote below.
  if (ext.bm25_rank != null) {
    scoreTerms.push({ label: "by keyword", value: `#${ext.bm25_rank + 1}` });
  }
  if (ext.vec_rank != null) {
    scoreTerms.push({ label: "by meaning", value: `#${ext.vec_rank + 1}` });
  }
  const footnoteParts: string[] = [];
  if (mode) footnoteParts.push(mode);
  if (rank != null && total != null) footnoteParts.push(`rank #${rank} of ${total}`);
  const scoreFootnote = footnoteParts.length ? footnoteParts.join(" · ") : undefined;

  const changed = hit.mtime_unix ?? hit.indexed_at_unix;
  const age = ago(changed);
  const tab = tabStop ? undefined : -1;
  // The link covers the card, so its tooltip says what the card can only cut or draw.
  const details = [hit.source_relative];
  if (changed != null) details.push(`changed ${new Date(changed * 1000).toLocaleString()}`);
  if (glyphs.length > 0) details.push(glyphs.map((g) => g.what).join(", "));

  return (
    <article className="kb-search-card" style={{ "--card-accent": accent } as CSSProperties}>
      <div className="kb-search-card__head">
        {hit.kb_category && (
          <span className="kb-search-card__badge kb-search-card__cat">{hit.kb_category}</span>
        )}
        {hit.kb_status && (
          <span className="kb-search-card__badge kb-search-card__status">{hit.kb_status}</span>
        )}
        {hit.kb_severity && (
          <span
            className="kb-search-card__badge kb-search-card__sev"
            data-sev={hit.kb_severity.toLowerCase()}
          >
            {hit.kb_severity}
          </span>
        )}
        {showCorpus && hit.kb && <span className="kb-search-card__corpus">{hit.kb}</span>}
        <span className="kb-search-card__folder">{folder}</span>
        {age && <span className="kb-search-card__age">{age}</span>}
      </div>

      {/* The link is the title, and its hit area is the whole card (its ::after): so the relevance chip below is a
          control of its own beside the link, not inside it. */}
      <h3 className="kb-search-card__title">
        <Link
          to={artifactHref(kb, hit.source_relative)}
          className="kb-search-card__link"
          aria-label={`Open ${hit.title || "(untitled)"}`}
          title={details.join("\n")}
          tabIndex={tab}
          onClick={() => void recordSearch(kb, query)}
        >
          {highlight(hit.title || "(untitled)", query)}
        </Link>
      </h3>

      {snippetText && (
        <p
          className={
            isMatchSnippet
              ? "kb-search-card__snippet kb-search-card__snippet--match"
              : "kb-search-card__snippet"
          }
        >
          {highlight(snippetText, query)}
        </p>
      )}

      <div className="kb-search-card__foot">
        {tags.slice(0, 3).map((t) => (
          <TagPill key={t} tag={t} accent={t === accentTag} />
        ))}
        {words > 0 && (
          <span className="kb-search-card__words">{words.toLocaleString()} words</span>
        )}
        {glyphs.map((g) => (
          <span key={g.what} className="kb-search-card__glyph" role="img" aria-label={g.what}>
            <g.I />
            {g.n && g.n > 1 && <span className="kb-search-card__glyph-n">{g.n}</span>}
          </span>
        ))}
        {scorePct > 0 && (
          <ScoreExplain
            label="relevance"
            total={hit.score ?? Number.NaN}
            terms={scoreTerms}
            footnote={scoreFootnote}
            tabIndex={tab}
          >
            <span className="kb-search-card__score" title="How well it matches. Click to see why.">
              <i style={{ width: `${Math.round(scorePct * 100)}%` }} />
            </span>
          </ScoreExplain>
        )}
        {hit.read_pct != null ? (
          <ReadingChip
            pct={hit.read_pct}
            isDone={hit.read_state === "read"}
            compact
          />
        ) : progress ? (
          <ReadingChip pct={progress.pct} isDone={progress.isDone} compact />
        ) : null}
        {openedAge && (
          <span className="kb-search-card__opened">opened {openedAge}</span>
        )}
      </div>
    </article>
  );
}

function propsEqual(
  a: SearchResultCardProps,
  b: SearchResultCardProps,
): boolean {
  return (
    a.hit === b.hit &&
    a.kb === b.kb &&
    a.query === b.query &&
    a.scoreMax === b.scoreMax &&
    a.progress === b.progress &&
    a.showCorpus === b.showCorpus &&
    a.mode === b.mode &&
    a.rank === b.rank &&
    a.total === b.total &&
    a.tabStop === b.tabStop
  );
}

export default memo(SearchResultCard, propsEqual);
