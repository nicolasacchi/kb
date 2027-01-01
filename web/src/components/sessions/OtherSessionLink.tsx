// PEERMSG - from a message to the session at its other end. kb looks for it only when a message is opened, and answers
// only when that session's own transcript has the message. Until then, and when it is not known, nothing is drawn: the
// row that holds this has the height of the link already, so nothing moves.

import { useQuery } from "@tanstack/react-query";
import type { ReactElement } from "react";
import { Link } from "react-router-dom";
import { findOtherEnd } from "../../api/found";
import type { Item } from "../../api/generated/Item";
import { sessionTurnUrl } from "../../lib/sessionsUrl";

export function OtherSessionLink({ item, className }: { item: Extract<Item, { item: "PeerMessage" }>; className: string }): ReactElement | null {
  const { msg_id, sent, name, at } = item;
  const atUnix = at === null ? Number.NaN : Math.floor(Date.parse(at) / 1000);
  const { data } = useQuery({
    queryKey: ["session-other-end", msg_id, sent],
    queryFn: ({ signal }) => findOtherEnd({ msg_id: msg_id ?? "", sent, at_unix: atUnix, ...(name === null ? {} : { name }) }, signal),
    enabled: msg_id !== null && Number.isFinite(atUnix),
    // One that is not saved yet can be there the next time it is opened.
    staleTime: (q) => (q.state.data?.session ? 10 * 60_000 : 0),
    refetchOnWindowFocus: false,
    retry: false,
  });
  const other = data?.session;
  if (!other) return null;
  return (
    <Link className={className} to={sessionTurnUrl(other.session_id, null)} data-testid="peer-open" aria-label={`Open the conversation ${other.title}`} title={other.title}>
      Open
    </Link>
  );
}
