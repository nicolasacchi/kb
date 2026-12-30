import { Link } from "react-router-dom";
import { useArtifactSessions } from "../../hooks/useSessions";
import { compactDate } from "../../lib/time";

/// Which session wrote this document: one line, one link. The daemon picks the
/// session (`written_by`); the full list stays under Sessions. It reads the
/// answer the rail already asks for, so it costs no request. Until there is an
/// answer, or when the request failed, nothing is drawn.
export default function WrittenByLine({
  kb,
  artifactId,
}: {
  kb: string;
  artifactId: string;
}) {
  const { writtenBy } = useArtifactSessions(kb, artifactId);
  if (writtenBy === undefined) return null;
  if (writtenBy === null) {
    return (
      <p className="kb-pinsp__written" data-testid="written-by">
        No session known
      </p>
    );
  }
  return (
    <p className="kb-pinsp__written" data-testid="written-by">
      {writtenBy.how === "edited" ? "Edited by " : "Written by "}
      <Link to={`/sessions/${encodeURIComponent(writtenBy.session_id)}`}>
        {writtenBy.display_name}
      </Link>
      , {compactDate(writtenBy.at)}
      {writtenBy.others > 0 && (
        <span title="other sessions that changed it"> +{writtenBy.others} edited</span>
      )}
    </p>
  );
}
