import { useState } from "react";
import { Link } from "react-router-dom";
import { useIdentity } from "../hooks/useArtifactHost";
import { useSlates } from "../hooks/useSlates";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useIsMobile } from "../hooks/useIsMobile";
import { useNowTick } from "../hooks/useNowTick";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { StateCard } from "@kb/ui/StateCard";
import {
  attentionCount,
  orderSlates,
  questionsForYouOn,
  splitQuiet,
} from "../lib/slateLanes";
import { boardError } from "../lib/boardWords";
import { glyphForKind } from "../lib/slateGlyphs";
import SlateIcon from "../components/slate/SlateIcon";
import EmptyState from "../components/EmptyState";
import { Icon } from "@kb/ui/icons";
import { sessionsUrl } from "../lib/sessionsUrl";
import { relativeAge } from "../lib/time";
import { buildHubUrl } from "../terminal/hub/termHub";
import type { SlateSummary } from "../api/slateTypes";

// SL4 — the slate list (the `/inbox` route's shape: one query, one ordered
// list of cards, deep-links into the thing itself).
//
// The order (`lib/slateLanes.orderSlates`): slates with a question for the
// operator first, then newest post first, closed last. Slates with no post
// for 14 days sit behind one button (`splitQuiet`). The daemon reports
// counts; it never reports a ranking, and this page must not start asking
// it to.

const SECTION_CHIPS = [
  { key: "hand_unack", kind: "hand", label: "unacked hands" },
  { key: "ask_open", kind: "ask", label: "open asks" },
  { key: "take_contested", kind: "take", label: "contested takes" },
  { key: "take_stale", kind: "take", label: "stale takes" },
  { key: "take_live", kind: "take", label: "live takes" },
  { key: "now", kind: "now", label: "now lines" },
  { key: "warn", kind: "warn", label: "warnings" },
  { key: "found", kind: "found", label: "found" },
  { key: "idea", kind: "idea", label: "ideas" },
  { key: "tried", kind: "tried", label: "tried" },
] as const;

/** To the page whose door this one is under (`lib/navItems.ts`). Its room is there before it is known which. */
function BackLink() {
  const identity = useIdentity();
  const terminals = identity?.terminal_admitted === true;
  return (
    <p className="slates-view__back">
      {identity === null ? null : (
        <Link to={terminals ? buildHubUrl({}) : sessionsUrl()} data-testid="slates-back">
          <Icon.ArrowLeft aria-hidden="true" /> {terminals ? "Terminals" : "Worklog"}
        </Link>
      )}
    </p>
  );
}

export default function SlatesRoute() {
  useDocumentTitle("Boards");
  const { slates, loading, error, retry } = useSlates();
  const isMobile = useIsMobile();
  const rows = orderSlates(slates);
  const now = useNowTick(60_000);
  const [showQuiet, setShowQuiet] = useState(false);
  const { shown, quiet } = splitQuiet(rows, now);

  const renderRow = (s: SlateSummary) => {
    const attention = attentionCount(s.counts);
    // D27 — how many sessions have reported a cursor here. Hidden at
    // zero (the attention chip's own reflex) and absent entirely on a
    // pre-v0.42 daemon, which is why it is read defensively rather
    // than rendered as a confident 0. It is NOT a rank term:
    // `orderSlates` never sees it.
    const served = s.sessions_served ?? 0;
    const forYou = questionsForYouOn(s);
    return (
      <li key={s.slug} className="slates-row">
        <Link
          className="slates-row__link"
          to={`/slates/${encodeURIComponent(s.slug)}`}
          data-testid={`slate-row-${s.slug}`}
        >
          <span className="slates-row__slug">{s.slug}</span>
          {/* When all that waits are questions for the operator, the
              line below says it in words; the bare number would only
              say it twice. */}
          {attention > 0 && attention !== forYou && (
            <span
              className="slates-row__attention"
              title="unacknowledged hands + open asks + contested takes + stale takes"
            >
              {attention} waiting
            </span>
          )}
          {s.closed && <span className="slates-row__closed">closed</span>}
          {served > 0 && (
            <span
              className="slates-row__served"
              title={`${served} session${served === 1 ? " has" : "s have"} been served this board. It says who got it, never who read it.`}
            >
              served {served}
            </span>
          )}
          <span className="slates-row__seq" title="number of the newest post">
            #{s.head_seq}
          </span>
          <span
            className="slates-row__age"
            title={`last post ${new Date(s.updated_unix * 1000).toLocaleString()}`}
          >
            {relativeAge(s.updated_unix)}
          </span>
        </Link>
        {forYou > 0 && (
          <Link
            className="slates-row__foryoulink"
            to={`/slates/${encodeURIComponent(s.slug)}`}
            data-testid={`slate-foryou-${s.slug}`}
          >
            <span className="slates-row__foryou">
              {forYou} question{forYou === 1 ? "" : "s"} for you
            </span>
          </Link>
        )}
        <div className="slates-row__counts">
          {SECTION_CHIPS.filter((c) => (s.counts?.[c.key] ?? 0) > 0).map(
            (c) => {
              const g = glyphForKind(c.kind);
              return (
                <span
                  key={c.key}
                  className="slates-row__chip"
                  title={c.label}
                  style={{ ["--slate-kind" as string]: `var(${g.token})` }}
                >
                  {!isMobile && <SlateIcon name={g.icon} />}
                  <span className="slates-row__chip-n">
                    {s.counts[c.key]}
                  </span>
                  <span className="slates-row__chip-w">{c.label}</span>
                </span>
              );
            },
          )}
        </div>
      </li>
    );
  };

  return (
    <div className="slates-view">
      <BackLink />
      <header className="slates-view__head">
        <h1 className="slates-view__title">Boards</h1>
        <p className="slates-view__sub">
          One board per project: what is in flight, who holds what, what has
          already been tried. The same ledger every agent reads as a digest.
        </p>
      </header>

      {error && (
        <div className="slates-view__error" role="alert">
          {rows.length > 0
            ? "The boards could not be read again, so this list may be old."
            : `Couldn’t load the boards: ${boardError(error)}`}{" "}
          <button type="button" className="slate-board__retry" onClick={retry}>
            Try again
          </button>
        </div>
      )}

      {loading && <LoadingRows rows={4} rowHeight="98px" label="Loading the boards" />}

      {!error && !loading && rows.length === 0 && isMobile && (
        <StateCard
          kind="empty"
          title="No boards yet"
          reason="A project gets its board with the first post. An agent writes it, or you do with this command."
          cli='kb slate post found "…"'
        />
      )}

      {!error && !loading && rows.length === 0 && !isMobile && (
        <EmptyState
          icon={<Icon.Tasks />}
          title="No boards yet"
          hint="A project gets its board with the first post. An agent writes it, or you do with this command."
          cli="kb slate post found &quot;…&quot;"
        />
      )}

      {rows.length > 0 && (
        <ul className="slates-list">{shown.map(renderRow)}</ul>
      )}
      {quiet.length > 0 && (
        <>
          <button
            type="button"
            className="slates-view__quiet"
            aria-expanded={showQuiet}
            onClick={() => setShowQuiet((o) => !o)}
          >
            {showQuiet ? "Hide" : "Show"} {quiet.length} quiet project{quiet.length === 1 ? "" : "s"}
          </button>
          {showQuiet && <ul className="slates-list">{quiet.map(renderRow)}</ul>}
        </>
      )}
    </div>
  );
}
