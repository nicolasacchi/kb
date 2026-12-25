import type { ReactNode } from "react";
import { useParams } from "react-router";
import EmptyState from "../components/EmptyState";
import InlineMarkdown from "../components/InlineMarkdown";
import LoadFailed from "../components/LoadFailed";
import MetaLine from "../components/MetaLine";
import PageHeader from "../components/PageHeader";
import { useLanes } from "../hooks/useLanes";
import { useListScrollRestoration } from "../hooks/useScrollRestoration";
import { formatCount } from "../lib/format";
import { formatLastIngest, isFamilyTemplate } from "../lib/lanes";
import { LoadingRows } from "@kb/ui/LoadingRows";
import "../styles/lanes.css";

/// V76-R3a — `/r/:repo/~lanes`: the aug-lane/1 registry dock.
///
/// Mounted the way every other repo-scoped sentinel is (§D1: a lazy route
/// in `app.tsx` beside `~todos`/`~rails`, NOT a second app shell and not a
/// new Desk center mode). Numbers on this page are the daemon's: fact/run
/// counts and last ingest come off `GET /api/lanes`. A family template is
/// shown and labelled, never treated as addressable.
export default function Lanes() {
  useListScrollRestoration();
  const { repo = "" } = useParams<{ repo: string }>();
  const q = useLanes(repo);

  const page = (state: string, children: ReactNode) => (
    <main className="kbc-lanes" data-kbc-lanes data-kbc-lanes-state={state} id="main">
      <PageHeader
        title={`Lanes — ${repo}`}
        lede={
          <>
            A lane adds facts from another tool, such as test coverage. The daemon's config turns it on:{" "}
            <code>[lanes] enabled</code>.
          </>
        }
      />
      {children}
    </main>
  );

  if (q.isLoading) {
    return page("loading", <LoadingRows rows={8} rowHeight="38px" label="Loading the lanes" />);
  }
  if (!q.data) {
    return page("error", <LoadFailed what="the lanes" error={q.error} onRetry={() => void q.refetch()} />);
  }
  const { lanes } = q.data;
  const unknown = q.data.unknown_enabled ?? [];
  const failed = q.error && (
    <LoadFailed what="the lanes" error={q.error} onRetry={() => void q.refetch()} stale />
  );
  if (lanes.length === 0) {
    return page(
      "empty",
      <>
        {failed}
        <EmptyState title="No lanes" hint="This daemon knows no lanes." />
      </>,
    );
  }

  return page(
    "ready",
    <>
      {failed}
      {unknown.length > 0 && (
        <div data-kbc-lanes-unknown>
          <MetaLine
            className="kbc-lanes__unknown"
            items={[`The config turns on lanes this daemon does not know: ${unknown.join(", ")}`]}
          />
        </div>
      )}
      <table className="kbc-lanes__table">
        <thead>
          <tr>
            <th>Lane</th>
            <th>Kind</th>
            <th>State</th>
            <th data-kbc-col-numeric>Facts</th>
            <th data-kbc-col-numeric>Runs</th>
            <th>Last run</th>
            <th title="Older facts are dropped after this time.">Kept for</th>
          </tr>
        </thead>
        <tbody>
          {lanes.map((lane) => {
            const template = isFamilyTemplate(lane);
            return (
              <tr
                key={lane.id}
                data-kbc-lanes-row={lane.id}
                data-kbc-lanes-enabled={lane.enabled ? "1" : "0"}
                data-kbc-lanes-family={lane.family ? "1" : undefined}
              >
                <td className="kbc-lanes__id">{lane.id}</td>
                <td data-label="Kind">{template ? "template" : lane.kind}</td>
                <td
                  data-label="State"
                  className={!template && lane.enabled ? "kbc-lanes__on" : "kbc-lanes__off"}
                  title={template ? "A pattern for lane names, not a lane of its own." : undefined}
                >
                  {template ? "—" : lane.enabled ? "on" : "off"}
                </td>
                <td data-kbc-col-numeric data-label="Facts">
                  {lane.facts == null ? "—" : formatCount(lane.facts)}
                </td>
                <td data-kbc-col-numeric data-label="Runs">
                  {lane.runs == null ? "—" : formatCount(lane.runs)}
                </td>
                <td data-label="Last run">{formatLastIngest(lane.last_ingest_at)}</td>
                <td data-label="Kept for">{lane.retention_days}d</td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {lanes.map(
        (lane) =>
          lane.note && (
            <p key={`${lane.id}-note`} className="kbc-lanes__note" data-kbc-lanes-note={lane.id}>
              <span className="kbc-lanes__id">{lane.id}</span>: <InlineMarkdown text={lane.note} />
            </p>
          ),
      )}
    </>,
  );
}
