import { Icon } from "./icons";
import "./statemark.css";

/** Phone-only attention glyph: a question waiting (`asks`, Comment in warn) or
 *  a finished run (`finished`, Check in accent). Replaces ASCII "?" and "+". */
export type AttentionKind = "asks" | "finished";

export const ATTENTION_LABELS: Record<AttentionKind, string> = {
  asks: "needs you",
  finished: "finished",
};

export function AttentionMark({ kind }: { kind: AttentionKind }) {
  const Glyph = kind === "asks" ? Icon.Comment : Icon.Check;
  return (
    <span role="img" aria-label={ATTENTION_LABELS[kind]} data-kind={kind} className={`kb-attmark kb-attmark--${kind}`}>
      <Glyph aria-hidden="true" />
    </span>
  );
}
