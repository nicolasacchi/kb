import { Link } from "react-router-dom";
import { useArtifactSessions } from "../../hooks/useSessions";
import { sessionTurnUrl } from "../../lib/sessionsUrl";
import { compactDate } from "../../lib/time";

/// Which session wrote this document: one line, one link. The daemon picks the
/// session (`written_by`); the full list stays under Sessions, which reads the
/// same answer. The line is there from the start, empty until the answer and
/// when the request failed, so nothing under it moves.
export default function WrittenByLine({
  kb,
  artifactId,
}: {
  kb: string;
  artifactId: string;
}) {
  const { writtenBy } = useArtifactSessions(kb, artifactId);
  return (
    <p className="kb-panel__meta kb-pinsp__written" data-testid="written-by">
      {writtenBy === null && "No session known"}
      {writtenBy && (
        <>
          {writtenBy.how === "kept" ? "Kept from " : writtenBy.how === "edited" ? "Edited by " : "Written by "}
          <Link to={sessionTurnUrl(writtenBy.session_id, null)}>
            {writtenBy.display_name}
          </Link>
          , {compactDate(writtenBy.at)}
          {writtenBy.others > 0 && (
            <span title="other sessions that changed it"> +{writtenBy.others} edited</span>
          )}
        </>
      )}
    </p>
  );
}
