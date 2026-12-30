import { useState } from "react";
import { Link } from "react-router-dom";
import { IconBtn } from "@kb/ui/IconBtn";
import { Icon } from "@kb/ui/icons";
import { Menu } from "@kb/ui/Menu";
import { MoreSheet } from "@kb/ui/MoreSheet";
import { useIsMobile } from "../../hooks/useIsMobile";
import type { ListSummary } from "../../api/client";

// RL-track — one reading list on the /lists index, as a row of two lines: title (the whole row leads to the list),
// kb chip and "pinned"; then the progress bar and what is left. Pin and archive are behind "...". The one "Continue
// reading" of the page is above the rows (ContinueCard).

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
  if (list.entry_count === 0) return "No documents yet";
  if (list.read_count === list.entry_count) return "All read";
  const counts = `${list.read_count} of ${list.entry_count} read`;
  if (list.remaining_minutes > 0) return `${counts}, ${list.remaining_minutes} min left`;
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
  const isMobile = useIsMobile();
  const [moreOpen, setMoreOpen] = useState(false);
  const detailHref = `/lists/${encodeURIComponent(list.kb)}/${encodeURIComponent(list.id)}`;
  const rows = [
    {
      id: "list-card-pin",
      icon: <Icon.Pin />,
      label: list.pinned ? "Unpin" : "Pin",
      onSelect: () => onPin(list, !list.pinned),
    },
    {
      id: "list-card-archive",
      icon: <Icon.Archive />,
      label: list.archived ? "Unarchive" : "Archive",
      onSelect: () => onArchive(list, !list.archived),
    },
  ];

  return (
    <article className={`kb-list-card ${isMobile ? "kb-list-card--phone" : ""}`} data-testid="list-card">
      <header className="kb-list-card__head">
        <Link className="kb-list-card__title" to={detailHref} title={list.title}>
          {list.title}
        </Link>
        <span className="kb-list-card__kb">{list.kb}</span>
        {list.pinned && <span className="kb-list-card__pinned">pinned</span>}
        <span className="kb-list-card__spacer" />
        <span className="kb-list-card__menu">
          {isMobile ? (
            <>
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
                rows={rows.map((r) => ({ icon: r.icon, label: r.label, testId: r.id, onSelect: r.onSelect }))}
              />
            </>
          ) : (
            <Menu
              align="end"
              trigger={{
                label: "more actions",
                testId: "list-card-more",
                className: "kb-list-card__more",
                icon: <Icon.More aria-hidden="true" />,
              }}
              items={rows.map((r) => ({
                id: r.id,
                label: r.label,
                icon: r.icon,
                attrs: { "data-testid": r.id },
                onSelect: r.onSelect,
              }))}
            />
          )}
        </span>
      </header>
      <footer className="kb-list-card__foot">
        {list.entry_count > 0 && <ListProgressBar list={list} />}
        <span className="kb-list-card__stats">{listStatsLine(list)}</span>
      </footer>
    </article>
  );
}
