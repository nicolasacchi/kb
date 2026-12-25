// Text begun in the slate composer and not posted: it outlives a close, a
// reload and a refusal by the daemon. Kept by the comment drafts' own store
// (`lib/drafts.ts`: this browser only, seven days), under the slate's name.

import type { SlateKind } from "../api/slateTypes";
import { clearDraft, readDraft, writeDraft } from "./drafts";

/// The first part of the key, where a comment draft has its kb.
const SPACE = "slate";

/// What the text is for. A post body has the same three fields, so the route
/// can clear by what was sent.
export type SlateDraftTarget = {
  kind?: SlateKind;
  re?: number;
  supersedes?: number;
};

export type SlateDraftFields = {
  kind: SlateKind;
  line: string;
  body: string;
  topic: string;
  subject: string;
  failed: string;
  refs: string;
  to: string;
};

/// A new post, a rewrite of #n and an answer to #n are three texts, never one.
export function slateDraftSlot(t: SlateDraftTarget | undefined): string {
  if (t?.supersedes !== undefined) return `edit:${t.supersedes}`;
  if (t?.re !== undefined) return `${t.kind ?? "post"}:${t.re}`;
  return "post";
}

export function readSlateDraft(
  slug: string,
  target: SlateDraftTarget | undefined,
): SlateDraftFields | null {
  const raw = readDraft(SPACE, slug, slateDraftSlot(target));
  if (raw === "") return null;
  try {
    const v = JSON.parse(raw) as Partial<Record<keyof SlateDraftFields, unknown>>;
    const text = (k: keyof SlateDraftFields): string => {
      const x = v[k];
      return typeof x === "string" ? x : "";
    };
    if (typeof v.kind !== "string") return null;
    return {
      kind: v.kind as SlateKind,
      line: text("line"),
      body: text("body"),
      topic: text("topic"),
      subject: text("subject"),
      failed: text("failed"),
      refs: text("refs"),
      to: text("to") || "any",
    };
  } catch {
    return null;
  }
}

/// A form with no words in it is no draft: a kind or an addressee alone is
/// nothing to come back to.
export function writeSlateDraft(
  slug: string,
  target: SlateDraftTarget | undefined,
  f: SlateDraftFields,
): void {
  const words = `${f.line}${f.body}${f.subject}${f.failed}${f.refs}`.trim();
  writeDraft(SPACE, slug, slateDraftSlot(target), words === "" ? "" : JSON.stringify(f));
}

export function clearSlateDraft(slug: string, target: SlateDraftTarget | undefined): void {
  clearDraft(SPACE, slug, slateDraftSlot(target));
}
