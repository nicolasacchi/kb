import type { ReactNode } from "react";

/** One group of the page Search: a heading, its rows, and what did not answer. */
export type FoundPartProps = {
  id: string;
  title: string;
  /** The rows, already in their list items. */
  children: ReactNode;
  count: number;
  /** Nothing came back at all; the sentence that says so. */
  failed?: string;
  /** The corpora that gave no answer. The rows are those of the others. */
  missing?: readonly string[];
  /** It is being asked again; the group stays where it is meanwhile. */
  busy?: boolean;
  onRetry?: () => void;
  /** The one way to more of this kind, under the rows. */
  foot?: ReactNode;
};

export default function FoundPart({ id, title, children, count, failed, missing = [], busy = false, onRetry, foot }: FoundPartProps) {
  const trouble = failed ?? (missing.length > 0 ? `No answer from: ${missing.join(", ")}.` : null);
  return (
    <section className="kb-search-group" data-part={id} aria-labelledby={`kb-search-${id}`}>
      <h2 className="kb-search-group__name" id={`kb-search-${id}`}>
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
          <button type="button" className="kb-lib__clear" disabled={busy} onClick={onRetry}>
            {busy ? "Asking again" : "Try again"}
          </button>
        </p>
      )}
      {foot}
    </section>
  );
}
