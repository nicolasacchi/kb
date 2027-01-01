// PEERMSG - a message between two agent sessions, in words. It is another session's text or text to one, never what
// the person wrote. The same words as `peer_label` in `kb-core/src/sessions/view.rs`.

/** "Message from Garden path". A session without a name is "another session". */
export function peerLabel(sent: boolean, name: string | null): string {
  return `Message ${sent ? "to" : "from"} ${name ?? "another session"}`;
}
