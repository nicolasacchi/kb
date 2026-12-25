import { Link } from "react-router-dom";
import { WorklogTabs } from "../components/nav/SectionTabs";
import { useSlates } from "../hooks/useSlates";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useIsMobile } from "../hooks/useIsMobile";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { StateCard } from "@kb/ui/StateCard";
import { attentionCount, orderSlates } from "../lib/slateLanes";
import { glyphForKind } from "../lib/slateGlyphs";
import SlateIcon from "../components/slate/SlateIcon";
import EmptyState from "../components/EmptyState";
import { Icon } from "@kb/ui/icons";
import { relativeAge } from "../lib/time";

// SL4 — the slate list (the `/inbox` route's shape: one query, one ordered
// list of cards, deep-links into the thing itself).
//
// A slate is per-project coordination, so this page ranks by ATTENTION —
// unacknowledged hands, open asks, contested takes, stale takes — and then
// by recency. That sum is `lib/slateLanes.attentionCount`, the SAME function
// the nav chip uses, computed client-side off the daemon's per-section
// counts. The daemon reports counts; it never reports a ranking, and this
// page must not start asking it to.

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

export default function SlatesRoute() {
  useDocumentTitle("Slates");
  const { slates, loading, error, retry } = useSlates();
  const isMobile = useIsMobile();
  const rows = orderSlates(slates);

  return (
    <div className="slates-view">
      <WorklogTabs />
      <header className="slates-view__head">
        <h1 className="slates-view__title">Slates</h1>
        <p className="slates-view__sub">
          One board per project: what is in flight, who holds what, what has
          already been tried. The same ledger every agent reads as a digest.
        </p>
      </header>

      {error && (
        <div className="slates-view__error" role="alert">
          {rows.length > 0
            ? "The slates could not be read again, so this list may be old."
            : `Couldn’t load the slates: ${error}`}{" "}
          <button type="button" className="slate-board__retry" onClick={retry}>
            Try again
          </button>
        </div>
      )}

      {loading && <LoadingRows rows={4} rowHeight="98px" label="Loading slates" />}

      {!error && !loading && rows.length === 0 && isMobile && (
        <StateCard
          kind="empty"
          title="No slates yet"
          reason="A slate is created by the first post to it, from an agent or from this page once one exists."
          cli='kb slate post found "…"'
        />
      )}

      {!error && !loading && rows.length === 0 && !isMobile && (
        <EmptyState
          icon={<Icon.Tasks />}
          title="No slates yet"
          hint="A slate is created by the first post to it, from an agent or from this page once one exists."
          cli="kb slate post found &quot;…&quot;"
        />
      )}

      {rows.length > 0 && (
        <ul className="slates-list">
          {rows.map((s) => {
            const attention = attentionCount(s.counts);
            // D27 — how many sessions have reported a cursor here. Hidden at
            // zero (the attention chip's own reflex) and absent entirely on a
            // pre-v0.42 daemon, which is why it is read defensively rather
            // than rendered as a confident 0. It is NOT a rank term:
            // `orderSlates` never sees it.
            const served = s.sessions_served ?? 0;
            const forYou = s.closed ? 0 : (s.ask_for_you ?? 0);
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
                      title={`${served} session${served === 1 ? " has" : "s have"} been served this slate. It says who got it, never who read it.`}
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
                {s.topics.length > 0 && (
                  <div className="slates-row__topics">
                    {s.topics.map((t) => (
                      <Link
                        key={t}
                        className="slate-topic"
                        to={`/slates/${encodeURIComponent(s.slug)}?topic=${encodeURIComponent(t)}`}
                      >
                        {t}
                      </Link>
                    ))}
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
