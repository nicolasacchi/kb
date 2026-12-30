// What a live session holds, under its title in the Now band: the newest live
// take, linking to its slate. The join is by exact session id and is made by
// the caller's map (`lib/slateLanes.takesBySession`); no take, no line. The
// subject is post text and is drawn as text.

import { Link } from "react-router-dom";
import type { SessionTake } from "../lib/slateLanes";
import { timeAgo } from "../lib/time";

export default function SessionTakeLine({ take, now }: { take?: SessionTake; now: number }) {
  if (!take) return null;
  const age = timeAgo(take.atUnix, now);
  return (
    <Link
      to={`/slates/${encodeURIComponent(take.slug)}`}
      className="kb-take-line"
      data-testid="now-row-take"
      title={`${take.subject} (${take.slug})`}
    >
      <span className="kb-take-line__text">Took: {take.subject}</span>
      {age && <span className="kb-take-line__tail">, {age}</span>}
      {take.more > 0 && <span className="kb-take-line__more">+{take.more}</span>}
    </Link>
  );
}
