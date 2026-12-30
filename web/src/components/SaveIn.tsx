import type { ProjectHere } from "../lib/projectHere";
import { outsideMark, saveInGroups, saveInText } from "../lib/saveIn";

/** The options of a "save in" list: the corpora of the project the person is at first, and a mark on what is seen outside. */
export function SaveInOptions<T extends { name: string }>({
  rows,
  at,
  text = (row) => row.name,
}: {
  rows: readonly T[];
  at: ProjectHere;
  text?: (row: T) => string;
}) {
  const { mine, others } = saveInGroups(rows, at.corpora);
  const option = (k: T) => (
    <option key={k.name} value={k.name}>
      {text(k) + outsideMark(k.name, at)}
    </option>
  );
  if (mine.length === 0) return <>{others.map(option)}</>;
  return (
    <>
      <optgroup label={`This project: ${at.label}`}>{mine.map(option)}</optgroup>
      {others.length > 0 && <optgroup label="Others">{others.map(option)}</optgroup>}
    </>
  );
}

/** One line about the corpus that is chosen. */
export function SaveInNote({ kb, at, className = "kb-savein-note" }: { kb: string; at: ProjectHere; className?: string }) {
  const text = saveInText(kb, at);
  return text === "" ? null : (
    <p className={className} data-testid="save-in-note">
      {text}
    </p>
  );
}
