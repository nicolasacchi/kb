// The one card `/slates/<board>?post=<n>` puts on top when the board does not
// draw post n: what it said, in plain words why it is not below, and at most
// one button to the post that stands for it now.

import CommentBody from "../CommentBody";
import { glyphForKind } from "../../lib/slateGlyphs";
import { relativeAge } from "../../lib/time";
import type { Post } from "../../api/generated/Post";
import type { PostDetail } from "../../api/generated/PostDetail";

type Props = {
  seq: number;
  detail: PostDetail | undefined;
  /// The topic the board is filtered to.
  topic: string | null;
  /// The aged posts could not be read, so this one may be among them.
  olderUnread: boolean;
  /// The daemon knows no such number on this slate.
  missing: boolean;
  error: string | null;
  onRetry: () => void;
  onOpen: (seq: number) => void;
};

/// Why the board leaves this post out, read from the posts that act on it.
/// `next` is the one post worth going to from here.
export function whyNotShown(
  post: Post,
  thread: readonly Post[],
  topic: string | null = null,
  olderUnread = false,
): { words: string; next?: number } {
  if (post.kind === "answer" || post.kind === "done" || post.kind === "drop" || post.kind === "mark") {
    const word = post.kind === "answer" ? "An answer" : "A note";
    return post.re == null
      ? { words: "Not shown on the board." }
      : { words: `${word} to post #${post.re}.`, next: post.re };
  }
  if (thread.some((p) => p.kind === "drop" && p.re === post.seq)) return { words: "Dropped." };
  const newer = [...thread].reverse().find((p) => p.supersedes === post.seq);
  if (newer) return { words: `Edited. The newer text is post #${newer.seq}.`, next: newer.seq };
  if (thread.some((p) => p.kind === "done" && p.re === post.seq && p.abandoned == null)) {
    return { words: "Closed." };
  }
  const taken = post.kind === "hand" && thread.find((p) => p.kind === "take" && p.re === post.seq);
  if (taken) return { words: `Taken up in post #${taken.seq}.`, next: taken.seq };
  if (olderUnread) {
    return { words: "The older posts could not be read. This one may be among them." };
  }
  if (topic !== null && post.topic !== undefined && post.topic !== topic) {
    return { words: `Not shown, because only the topic “${topic}” is on the board now.` };
  }
  if (post.kind === "now") return { words: "An earlier status line. A newer one took its place." };
  if (post.kind === "take") return { words: "No longer being worked on." };
  return { words: "Not shown on the board." };
}

export default function PostCard({ seq, detail, topic, olderUnread, missing, error, onRetry, onOpen }: Props) {
  if (!detail) {
    if (!error) return null;
    return (
      <section className="slate-asked" id="slate-asked" aria-label={`Post ${seq}`}>
        <p className="slate-asked__line" role={missing ? undefined : "alert"}>
          {missing
            ? `No post #${seq} on this board now. It may be archived, or the number may be wrong.`
            : `Post #${seq} could not be read.`}
        </p>
        {!missing && (
          <button type="button" className="slate-asked__act" onClick={onRetry}>
            Try again
          </button>
        )}
      </section>
    );
  }
  const { post, thread } = detail;
  const { words, next } = whyNotShown(post, thread, topic, olderUnread);
  const who = post.prov.origin === "human" ? "you" : post.prov.harness;
  return (
    <section className="slate-asked" id="slate-asked" aria-label={`Post ${seq}`}>
      <p className="slate-asked__meta">
        #{post.seq} · {glyphForKind(post.kind).word} · {who} · {relativeAge(post.at)}
      </p>
      <p className="slate-asked__line">{post.line}</p>
      {post.body && <CommentBody body={post.body} className="slate-card__md" />}
      <p className="slate-asked__state">{words}</p>
      {next !== undefined && (
        <button type="button" className="slate-asked__act" onClick={() => onOpen(next)}>
          Show post #{next}
        </button>
      )}
    </section>
  );
}
