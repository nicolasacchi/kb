// A made-up conversation with two ways, for every place that shows it.
import type { SessionWay } from "../api/generated/SessionWay";

/** The link of "Reader fonts, way 2" to the first way. */
export const mkWay = (o: Partial<SessionWay> = {}): SessionWay => ({
  kind: "way",
  harness: "claude",
  session_id: "s-first",
  title: "Reader fonts",
  captured: true,
  left_at: { message_key: "m12", n: 12 },
  by: "you",
  at_unix: 1_000,
  state: "opened",
  proof: "act",
  ...o,
});

export const ORIGIN_WORDS = 'Another way, from message 12 of "Reader fonts"';
