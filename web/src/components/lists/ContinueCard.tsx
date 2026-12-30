import { Link } from "react-router-dom";
import { LoadingRows } from "@kb/ui/LoadingRows";
import type { ListSummary } from "../../api/client";
import { useListDetail } from "../../hooks/useLists";
import { continueTarget, entryTrailHref } from "../../lib/listTrail";

/** The first thing on the page Lists: the next document of the list used last, and the page's one filled button. */
export default function ContinueCard({ list }: { list: ListSummary }) {
  const { entries, loading, error } = useListDetail(list.kb, list.id);
  const next = continueTarget(entries);
  const href = next && entryTrailHref(list.kb, list.id, next);
  if (!loading && (error || !next || !href)) return null;
  return (
    <section className="kb-lists__cont" aria-label="Continue">
      <h2 className="kb-lists__section-title">Continue</h2>
      {/* The box has its height before the list has answered, so nothing under it moves. */}
      <div className="kb-lists__contbox">
        {next && href ? (
          <>
            <div className="kb-lists__conttext">
              <p className="kb-lists__conttitle">{next.title ?? next.source_relative}</p>
              <p className="kb-lists__contline">
                {[
                  list.title,
                  `${next.position + 1} of ${list.entry_count}`,
                  ...(next.est_minutes != null ? [`about ${next.est_minutes} min`] : []),
                ].join(", ")}
              </p>
            </div>
            <Link className="kb-lists__go" to={href}>
              Continue reading
            </Link>
          </>
        ) : (
          <LoadingRows rows={1} rowHeight="40px" label="Loading the next document" />
        )}
      </div>
    </section>
  );
}
