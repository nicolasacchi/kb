import { useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { IconBtn } from "@kb/ui/IconBtn";
import { Icon } from "@kb/ui/icons";
import { MoreSheet } from "@kb/ui/MoreSheet";
import { useIsMobile } from "../../hooks/useIsMobile";
import { fetchList, type ListSummary } from "../../api/client";
import { continueTarget, entryTrailHref } from "../../lib/listTrail";

// RL-track — one reading list on the /lists index: title (→ detail),
// kb chip, clamped description, segmented progress bar, "3/7 read ·
// ~38m left", pin/archive toggles, and Continue reading (jumps into the
// first unread entry's trail).

export function ListProgressBar({ list }: { list: ListSummary }) {
  const total = Math.max(1, list.entry_count);
  const seg = (n: number) => `${(n / total) * 100}%`;
  return (
    <div
      className="kb-list-progress"
      role="img"
      aria-label={`${list.read_count} of ${list.entry_count} read`}
    >
      <span
        className="kb-list-progress__read"
        style={{ width: seg(list.read_count) }}
      />
      <span
        className="kb-list-progress__inprog"
        style={{ width: seg(list.in_progress_count) }}
      />
    </div>
  );
}

export function listStatsLine(list: ListSummary): string {
  const counts = `${list.read_count}/${list.entry_count} read`;
  if (list.entry_count === 0) return "no documents yet";
  if (list.remaining_minutes > 0)
    return `${counts} · ~${list.remaining_minutes}m left`;
  return counts;
}

export default function ListCard({
  list,
  onPin,
  onArchive,
}: {
  list: ListSummary;
  onPin: (l: ListSummary, pinned: boolean) => void;
  onArchive: (l: ListSummary, archived: boolean) => void;
}) {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const isMobile = useIsMobile();
  const [moreOpen, setMoreOpen] = useState(false);
  const detailHref = `/lists/${encodeURIComponent(list.kb)}/${encodeURIComponent(list.id)}`;

  // Continue reading — the index summary doesn't carry entries, so
  // resolve the first unread target through the (cached) detail fetch.
  const onContinue = async () => {
    try {
      const detail = await queryClient.fetchQuery({
        queryKey: ["list", list.kb, list.id] as const,
        queryFn: ({ signal }) => fetchList(list.kb, list.id, signal),
      });
      const target = continueTarget(detail.entries);
      const href = target && entryTrailHref(list.kb, list.id, target);
      navigate(href ?? detailHref);
    } catch {
      navigate(detailHref);
    }
  };

  const empty = list.entry_count === 0;
  const allRead = !empty && list.read_count === list.entry_count;

  // PH2-TRIAGE-A - phone: Pin and More are 44 px icons (archive lives in the sheet) and Continue is one 44 px Play.
  if (isMobile) {
    const continueTitle = allRead ? "everything read" : "jump to the first unread entry";
    return (
      <article className="kb-list-card kb-list-card--phone" data-testid="list-card">
        <header className="kb-list-card__head">
          <Link className="kb-list-card__title" to={detailHref} title={list.title}>
            {list.title}
          </Link>
          <span className="kb-list-card__kb">{list.kb}</span>
          <span className="kb-list-card__spacer" />
          <IconBtn
            label={list.pinned ? "unpin" : "pin"}
            icon={<Icon.Pin aria-hidden="true" />}
            testId="list-card-pin"
            className={`kb-triage-ibtn ${list.pinned ? "is-on" : ""}`}
            aria-pressed={list.pinned}
            onClick={() => onPin(list, !list.pinned)}
          />
          <IconBtn
            label="more actions"
            icon={<Icon.More aria-hidden="true" />}
            testId="list-card-more"
            className="kb-triage-ibtn"
            aria-haspopup="dialog"
            aria-expanded={moreOpen}
            onClick={() => setMoreOpen(true)}
          />
          <MoreSheet
            open={moreOpen}
            onClose={() => setMoreOpen(false)}
            title="list actions"
            rows={[
              {
                icon: <Icon.Archive />,
                label: list.archived ? "Unarchive" : "Archive",
                testId: "list-card-archive",
                pressed: list.archived,
                onSelect: () => onArchive(list, !list.archived),
              },
            ]}
          />
        </header>
        {list.description && <p className="kb-list-card__desc">{list.description}</p>}
        {!empty && <ListProgressBar list={list} />}
        <footer className="kb-list-card__foot">
          <span className="kb-list-card__stats">{listStatsLine(list)}</span>
          {empty ? (
            <Link className="kb-list-card__continue kb-triage-wordbtn" to={detailHref}>
              Add documents
            </Link>
          ) : (
            <IconBtn
              label="Continue reading"
              icon={<Icon.Play aria-hidden="true" />}
              testId="list-card-continue"
              titleText={continueTitle}
              className="kb-list-card__continue kb-triage-ibtn"
              disabled={allRead}
              onClick={() => void onContinue()}
            />
          )}
        </footer>
      </article>
    );
  }

  return (
    <article className="kb-list-card" data-testid="list-card">
      <header className="kb-list-card__head">
        <Link className="kb-list-card__title" to={detailHref} title={list.title}>
          {list.title}
        </Link>
        <span className="kb-list-card__kb">{list.kb}</span>
        <span className="kb-list-card__spacer" />
        <button
          type="button"
          className={`kb-list-card__act ${list.pinned ? "is-on" : ""}`}
          onClick={() => onPin(list, !list.pinned)}
          aria-pressed={list.pinned}
        >
          {list.pinned ? "unpin" : "pin"}
        </button>
        <button
          type="button"
          className={`kb-list-card__act ${list.archived ? "is-on" : ""}`}
          onClick={() => onArchive(list, !list.archived)}
          aria-pressed={list.archived}
        >
          {list.archived ? "unarchive" : "archive"}
        </button>
      </header>
      {list.description && (
        <p className="kb-list-card__desc">{list.description}</p>
      )}
      {!empty && <ListProgressBar list={list} />}
      <footer className="kb-list-card__foot">
        <span className="kb-list-card__stats">{listStatsLine(list)}</span>
        {empty ? (
          <Link className="kb-list-card__continue" to={detailHref}>
            Add documents
          </Link>
        ) : (
          <button
            type="button"
            className="kb-list-card__continue"
            onClick={() => void onContinue()}
            disabled={allRead}
            title={
              allRead
                ? "everything read"
                : "jump to the first unread entry"
            }
          >
            Continue reading
          </button>
        )}
      </footer>
    </article>
  );
}
