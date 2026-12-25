// What an agent wrote at the end of a session, rendered as the Markdown it is.
// It goes through `CommentBody`, so it has the same safety as a comment: raw
// HTML is escaped and an image on another host is a link, never a request.
//
// The server sends the first characters of the answer only. A cut one says so
// with a link to the whole answer in the transcript.

import { useMemo } from "react";
import { Link } from "react-router-dom";
import CommentBody from "../CommentBody";
import { closeCutMarkdown, isCut } from "../../lib/plainMarkdown";

export function SessionProse({
  text,
  className,
  kb,
  fullHref,
  testId,
}: {
  text: string;
  className: string;
  /** The session's corpus: its commit and file names link into kb-code when it has one. */
  kb?: string;
  /** Where the whole answer is; offered only when `text` is cut. */
  fullHref?: string | null;
  testId?: string;
}) {
  const body = useMemo(() => closeCutMarkdown(text), [text]);
  return (
    <>
      <div {...(testId ? { "data-testid": testId } : {})}>
        <CommentBody body={body} className={className} kb={kb} />
      </div>
      {fullHref && isCut(text) && (
        <p className="kb-ses__whole">
          <Link to={fullHref} data-testid="session-whole-answer">
            Read the whole answer
          </Link>
        </p>
      )}
    </>
  );
}
