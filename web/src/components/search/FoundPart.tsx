import type { ReactNode } from "react";

/** One group of the page Search: a heading, its rows, and what did not answer. */
export type FoundPartProps = {
  id: string;
  title: string;
  /** The rows say themselves what they are, so the heading is for a screen reader only. */
  bare?: boolean;
  /** The rows, already in their list items. */
  children: ReactNode;
  count: number;
  /** Nothing came back at all; the sentence that says so. */
  failed?: string;
  /** What gave no answer. The rows are those of the others. */
  missing?: readonly string[];
  /** It is being asked again; the group stays where it is meanwhile. */
  busy?: boolean;
  onRetry?: () => void;
  /** Under the rows, quietly: that there are more, and what to do. */
  note?: string;
  /** The one way to more of this kind, under the rows. */
  foot?: ReactNode;
};

export default function FoundPart({
  id,
  title,
  bare = false,
  children,
  count,
  failed,
  missing = [],
  busy = false,
  onRetry,
  note,
  foot,
}: FoundPartProps) {
  const trouble = failed ?? (missing.length > 0 ? `No answer from: ${missing.join(", ")}.` : null);
  return (
    <section className="kb-search-group" data-part={id} aria-labelledby={`kb-search-${id}`}>
      <h2 className={bare ? "gallery-sr" : "kb-search-group__name"} id={`kb-search-${id}`}>
        {title}
      </h2>
      {count > 0 && (
        <div className="kb-search__cards" role="list" aria-label={title}>
          {children}
        </div>
      )}
      {trouble && (
        <p className="kb-search__missing" role="status">
          {trouble}
          {onRetry && (
            <button type="button" className="kb-lib__clear" disabled={busy} onClick={onRetry}>
              {busy ? "Asking again" : "Try again"}
            </button>
          )}
        </p>
      )}
      {note && <p className="kb-search__quiet">{note}</p>}
      {foot}
    </section>
  );
}

/**
 * A group that was not here in time: one line of a fixed height, and it stays that line when the answer comes, so the
 * groups under it do not move. The rows are shown when the person asks for them.
 */
export function LatePart({
  id,
  title,
  settled,
  found,
  none,
  trouble,
  busy = false,
  onShow,
  onRetry,
}: {
  id: string;
  title: string;
  /** The answer is here. */
  settled: boolean;
  /** How many rows it has. */
  found: number;
  /** What is said when it has none. */
  none: string;
  /** What did not answer, or "". */
  trouble: string;
  busy?: boolean;
  onShow: () => void;
  onRetry?: () => void;
}) {
  const say = !settled || found > 0 ? "late" : trouble || none;
  const again = settled && found === 0 && trouble !== "" && onRetry !== undefined;
  return (
    <section className="kb-search__late" data-part={id} aria-label={title}>
      <span className="kb-search__late-text" role="status" title={trouble || undefined}>
        {title}: {say}.
      </span>
      {(!settled || found > 0) && (
        <button type="button" className="kb-lib__clear" disabled={!settled} aria-label={`Show ${title}`} onClick={onShow}>
          Show
        </button>
      )}
      {again && (
        <button type="button" className="kb-lib__clear" disabled={busy} onClick={onRetry}>
          {busy ? "Asking again" : "Try again"}
        </button>
      )}
    </section>
  );
}
