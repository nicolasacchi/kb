import { Link } from "react-router-dom";
import type { DocSummary } from "../../api/client";
import type { ReadingSummary } from "../../api/reading";
import { galleryUrl } from "../../lib/galleryUrl";
import { compactDate } from "../../lib/time";
import { toast } from "../../lib/toast";
import FolderCrumbLinks from "../FolderCrumbLinks";
import { fmtReadDur } from "./ReadingLine";

// What the document is: where it is filed, in one line under its title, and the
// facts one looks up now and then, in the panel's Details. Folder, category and
// last change lead to the Library filtered by them (`galleryUrl`, #35).

// ±7 days, in seconds, centred on the doc's mtime: the window the link of the
// last change opens.
const MTIME_WINDOW_SECS = 7 * 24 * 60 * 60;

export function formatUnix(unix: number): string {
  const d = new Date(unix * 1000);
  return d.toISOString().slice(0, 16).replace("T", " ");
}

export default function Passport({
  kb,
  doc,
  categoryCount,
}: {
  kb: string;
  doc: DocSummary;
  /// How many documents share the category; absent while unknown.
  categoryCount?: number;
}) {
  return (
    <p className="kb-panel__meta kb-pinsp__passport-line" data-testid="rail-passport">
      <span>
        <FolderCrumbLinks kb={kb} folder={doc.folder} linkClass="kb-pinsp__kv-link" />
      </span>
      {doc.kb_category && (
        <Link
          className="kb-pinsp__kv-link"
          to={galleryUrl(kb, { category: doc.kb_category })}
          title={`all ${doc.kb_category} documents${categoryCount === undefined ? "" : ` (${categoryCount})`}`}
        >
          {doc.kb_category}
        </Link>
      )}
      {doc.mtime_unix && (
        <Link
          className="kb-pinsp__kv-link"
          to={galleryUrl(kb, {
            from: doc.mtime_unix - MTIME_WINDOW_SECS,
            to: doc.mtime_unix + MTIME_WINDOW_SECS,
            sort: "recent",
            dir: "desc",
          })}
          title={`changed ${formatUnix(doc.mtime_unix)}; documents changed around then`}
        >
          changed {compactDate(doc.mtime_unix)}
        </Link>
      )}
    </p>
  );
}

function IdCopy({ id }: { id: string }) {
  return (
    <button
      type="button"
      className="kb-panel__btn kb-panel__btn--quiet"
      aria-label="Copy the id"
      onClick={() => {
        navigator.clipboard
          ?.writeText(id)
          .then(() => toast.ok("id copied"))
          .catch(() => toast.err("couldn't copy id"));
      }}
    >
      Copy
    </button>
  );
}

/// The rows of Details. What the document has none of is left out.
export function DocFacts({ doc, summary }: { doc: DocSummary; summary?: ReadingSummary | null }) {
  const file = doc.source_relative.split("/").pop() ?? doc.source_relative;
  const seen = summary && summary.visit_count > 0 ? summary : null;
  const interactive =
    doc.has_canvas || doc.has_form || doc.has_animation || doc.has_details || doc.has_drag;
  const rows: [string, React.ReactNode][] = [
    ["File", <code>{file}</code>],
    [
      "Id",
      <>
        <code>{doc.id.slice(0, 12)}</code> <IdCopy id={doc.id} />
      </>,
    ],
    ["Created", doc.created_unix && formatUnix(doc.created_unix)],
    ["Indexed", doc.indexed_at_unix && formatUnix(doc.indexed_at_unix)],
    ["Words", doc.word_count?.toLocaleString()],
    ["Drawings", doc.svg_count],
    ["Tables", doc.table_count],
    ["Code blocks", doc.code_block_count],
    ["Interactive", interactive && "yes"],
    ["Long read", doc.longread && "yes"],
    ["Read at reading pace", seen && `${seen.read_pct}%`],
    ["Active time", seen && fmtReadDur(seen.active_ms_total)],
    ["Visits", seen?.visit_count],
  ];
  return (
    <dl className="kb-pinsp__facts">
      {rows.map(([label, value]) =>
        value ? (
          <div key={label}>
            <dt>{label}</dt>
            <dd>{value}</dd>
          </div>
        ) : null,
      )}
    </dl>
  );
}
