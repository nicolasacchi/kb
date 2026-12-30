import { Fragment, type ReactNode } from "react";
import { groupByKind, type CorpusRow } from "../../lib/corpora";

/**
 * Settings show EVERY corpus, under the heading of what it holds: Documents,
 * Files, Memories, Sessions. With one group only there is no heading.
 */
export default function KbGroups<T extends CorpusRow>({
  rows,
  level: Heading = "h4",
  rowsClass,
  children,
}: {
  rows: readonly T[];
  /** "h3" where the cards themselves are headed by an h3, so the outline has no gap. */
  level?: "h3" | "h4";
  /** Puts the rows of each group in a div of this class. */
  rowsClass?: string;
  /** Draws one row; its root needs a `key`. */
  children: (row: T) => ReactNode;
}) {
  const groups = groupByKind(rows);
  return (
    <>
      {groups.map((g) => {
        const drawn = g.rows.map((r) => children(r));
        return (
          <Fragment key={g.kind}>
            {groups.length > 1 && <Heading className="settings__group">{g.title}</Heading>}
            {rowsClass ? <div className={rowsClass}>{drawn}</div> : drawn}
          </Fragment>
        );
      })}
    </>
  );
}
