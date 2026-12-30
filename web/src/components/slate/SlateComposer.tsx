import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import LazyMarkdownEditor from "../LazyMarkdownEditor";
import { Icon } from "@kb/ui/icons";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { useReturnFocus } from "./useReturnFocus";
import {
  clearSlateDraft,
  readSlateDraft,
  writeSlateDraft,
  type SlateDraftFields,
} from "../../lib/slateDraft";
import { glyphForKind } from "../../lib/slateGlyphs";
import type { SlateKind, SlatePostBody } from "../../api/slateTypes";
import { SPA_PROV } from "../../hooks/useSlates";

// The composer (§10 "Composer"). One form for every authored kind; the
// board's edit action opens it PREFILLED and submits with `supersedes`, so
// "rub out and rewrite" is the same code path as "write" — there is no
// in-place rewrite anywhere in this design.
//
// The wire caps are the form's caps: `line` ≤ 200, `body` ≤ 2,000, `refs`
// ≤ 8 (§9 / the rules matrix "Hand packet"). We show the counter rather
// than silently truncating — a truncated coordination line is worse than a
// refused one.
//
// Text not posted yet is kept (`lib/slateDraft.ts`): a close, a reload and a
// refusal by the daemon all leave it for the next time the same form opens.
//
// MOBILE (rules matrix "Mobile"): kind, line, topic and an ask's `to`
// (D35) ONLY. No body editor, no refs, no subject — the phone is a reader
// with a capture slot, and the non-goal that says so is load-bearing, not
// an omission.

/// The kinds a human authors from the board. `drop`, `mark`, `done` and
/// `answer` are ACTIONS on an existing card, not things you compose;
/// `answer` gets here through the ask card's own button (which prefills
/// `re`).
export const COMPOSER_KINDS: readonly SlateKind[] = [
  "found",
  "idea",
  "now",
  "warn",
  "ask",
  "hand",
  "take",
  "tried",
  "answer",
];

/// Addressees for an `ask` (AW1): `any` is the default and sends NO `to`
/// (absent ≡ any); `you` is the operator; the rest are harnesses.
export const ASK_TO_OPTIONS: readonly string[] = [
  "any",
  "you",
  "claude",
  "codex",
  "opencode",
  "grok",
  "omp",
];

export const LINE_MAX = 200;
export const BODY_MAX = 2000;
export const REFS_MAX = 8;

export type ComposerSeed = {
  kind?: SlateKind;
  line?: string;
  body?: string;
  topic?: string;
  subject?: string;
  refs?: string[];
  failed?: string;
  /// Set by "edit" — the post this one replaces. A post carrying
  /// `supersedes` MUST carry the target's kind (400 `kind-mismatch`), so the
  /// kind select is locked while it is set.
  supersedes?: number;
  /// Set by "answer" — the ask this answers.
  re?: number;
  /// The answered ask's line, echoed in the sheet: on the phone the sheet
  /// covers the board, so the question would otherwise be out of sight.
  reLine?: string;
  /// Prefill for an ask's addressee (an edit of an addressed ask).
  to?: string;
};

type Props = {
  /// The slate the text is kept for. Absent: nothing is kept.
  slug?: string;
  open: boolean;
  seed?: ComposerSeed;
  topics: readonly string[];
  mobile?: boolean;
  closed?: boolean;
  onClose: () => void;
  /// `null` means refused (the caller has said why): the form stays.
  onSubmit: (body: SlatePostBody) => Promise<unknown>;
};

export default function SlateComposer({
  slug,
  open,
  seed,
  topics,
  mobile = false,
  closed = false,
  onClose,
  onSubmit,
}: Props) {
  const uid = useId();
  // A found needs a ref and the mobile sheet has no ref input, so the phone
  // defaults to idea (rules matrix "Mobile").
  const [kind, setKind] = useState<SlateKind>(seed?.kind ?? (mobile ? "idea" : "found"));
  const [line, setLine] = useState(seed?.line ?? "");
  const [body, setBody] = useState(seed?.body ?? "");
  const [topic, setTopic] = useState(seed?.topic ?? "");
  const [subject, setSubject] = useState(seed?.subject ?? "");
  const [failed, setFailed] = useState(seed?.failed ?? "");
  const [refsText, setRefsText] = useState((seed?.refs ?? []).join(" "));
  const [to, setTo] = useState(seed?.to ?? "any");
  const [busy, setBusy] = useState(false);
  const lineRef = useRef<HTMLInputElement>(null);
  const [detent, setDetent] = useState<Detent>("peek");
  /// The form shows text kept from an earlier time.
  const [restored, setRestored] = useState(false);
  /// Someone typed since the form opened. Only then is anything written: the
  /// seed alone is no draft.
  const typed = useRef(false);

  useReturnFocus(open && !mobile);

  // Re-seed on every OPEN (an edit of a different card must not inherit the
  // last one's text). Keyed on the seed identity, not its fields, so typing
  // never gets clobbered mid-compose.
  const fill = useCallback(
    (kept: SlateDraftFields | null) => {
      typed.current = false;
      setRestored(kept !== null);
      // The phone's kind select has no `found` (it needs a ref), so its
      // default is `idea` here as in the initial state. A rewrite must carry
      // its target's kind, whatever the kept text says.
      const asked = seed?.supersedes !== undefined ? undefined : kept?.kind;
      const usable = asked === "found" && mobile ? undefined : asked;
      setKind(usable ?? seed?.kind ?? (mobile ? "idea" : "found"));
      setLine(kept?.line ?? seed?.line ?? "");
      setBody(kept?.body ?? seed?.body ?? "");
      setTopic(kept?.topic ?? seed?.topic ?? "");
      setSubject(kept?.subject ?? seed?.subject ?? "");
      setFailed(kept?.failed ?? seed?.failed ?? "");
      setTo(kept?.to ?? seed?.to ?? "any");
      setRefsText(kept?.refs ?? (seed?.refs ?? []).join(" "));
    },
    [seed, mobile],
  );
  useEffect(() => {
    if (!open) return;
    fill(slug ? readSlateDraft(slug, seed) : null);
    const t = setTimeout(() => lineRef.current?.focus(), 0);
    return () => clearTimeout(t);
  }, [open, seed, slug, fill]);

  useEffect(() => {
    if (!open || !slug || !typed.current) return;
    writeSlateDraft(slug, seed, { kind, line, body, topic, subject, failed, refs: refsText, to });
  }, [open, slug, seed, kind, line, body, topic, subject, failed, refsText, to]);

  /// Stable, because the editor takes it as a prop and re-renders on a new one.
  const editBody = useCallback((v: string) => {
    typed.current = true;
    setBody(v);
  }, []);

  /// A setter for the form's own controls: what they change is worth keeping.
  function byHand<T>(set: (v: T) => void): (v: T) => void {
    return (v) => {
      typed.current = true;
      set(v);
    };
  }

  function startOver() {
    if (slug) clearSlateDraft(slug, seed);
    fill(null);
    lineRef.current?.focus();
  }

  // Phone: the Sheet owns Esc, Back and CloseWatcher (one close request).
  useEffect(() => {
    if (!open || mobile) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, mobile, onClose]);

  useEffect(() => {
    if (open) setDetent("peek");
  }, [open]);

  const refs = useMemo(
    () => refsText.split(/\s+/).map((s) => s.trim()).filter(Boolean),
    [refsText],
  );
  const needsSubject = kind === "take" || kind === "hand";
  const overLine = line.length > LINE_MAX;
  const overBody = body.length > BODY_MAX;
  const overRefs = refs.length > REFS_MAX;
  // `ask` without a `?` is a 400 `ask-needs-question`; say so here rather
  // than making the daemon say it.
  const askNoQuestion = kind === "ask" && line.trim().length > 0 && !line.includes("?");
  // `found` without a ref is a 400 (§4: "post it as idea if it is a guess");
  // say so here too, and never offer `found` where refs cannot be typed.
  const foundNoRef = kind === "found" && (mobile || refs.length === 0);
  const canSubmit =
    !busy &&
    !closed &&
    line.trim().length > 0 &&
    !overLine &&
    !overBody &&
    !overRefs &&
    !askNoQuestion &&
    !foundNoRef &&
    (!needsSubject || subject.trim().length > 0);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (!canSubmit) return;
    setBusy(true);
    try {
      const post: SlatePostBody = {
        kind,
        line: line.trim(),
        prov: SPA_PROV,
      };
      if (!mobile && body.trim()) post.body = body;
      if (topic.trim()) post.topic = topic.trim();
      if (!mobile && needsSubject && subject.trim()) post.subject = subject.trim();
      if (!mobile && kind === "tried" && failed.trim()) post.failed = failed.trim();
      if (!mobile && refs.length) post.refs = refs;
      // Mobile addresses asks too (operator ruling 2026-11-13, design D35);
      // a hand edit never reaches the phone (edit is desktop-only).
      const keepsTo =
        to !== "any" &&
        (kind === "ask" || (kind === "hand" && seed?.supersedes !== undefined));
      if (keepsTo) post.to = to;
      if (seed?.supersedes !== undefined) post.supersedes = seed.supersedes;
      // `re` belongs to the kind it was seeded for (answer on an ask, take
      // on a hand): switching the kind away must not carry it onto an ask.
      if (seed?.re !== undefined && (kind === "answer" || kind === "take")) post.re = seed.re;
      if ((await onSubmit(post)) === null) return;
      typed.current = false;
      if (slug) clearSlateDraft(slug, seed);
      onClose();
    } finally {
      setBusy(false);
    }
  }

  const editing = seed?.supersedes !== undefined;
  const answering = !editing && seed?.re !== undefined && kind === "answer";

  const kindOptions = mobile ? COMPOSER_KINDS.filter((k) => k !== "found") : COMPOSER_KINDS;

  const form = (
      <form
        className={`slate-composer${open ? " is-open" : ""}`}
        id="slate-composer"
        hidden={!open}
        onSubmit={submit}
        aria-labelledby={`${uid}-title`}
        aria-describedby={answering ? `${uid}-re` : undefined}
      >
        <header className="slate-composer__head">
          <h2 className="slate-composer__title" id={`${uid}-title`}>
            {editing
              ? `Rewrite #${seed!.supersedes}`
              : answering
                ? `Answer #${seed!.re}`
                : "Post"}
          </h2>
          <button
            type="button"
            className="slate-composer__close"
            onClick={onClose}
            aria-label="Close composer"
          >
            <Icon.X />
          </button>
        </header>

        {answering && seed?.reLine && (
          <p className="slate-composer__re" id={`${uid}-re`} data-testid="slate-composer-re">
            <span className="slate-composer__re-n">#{seed.re}</span> {seed.reLine}
          </p>
        )}

        {closed && (
          <p className="slate-composer__note" role="alert">
            This board is closed. Reopen it before posting.
          </p>
        )}

        {restored && (
          <p className="slate-composer__kept" data-testid="slate-composer-kept">
            Your text from last time.{" "}
            <button type="button" className="slate-composer__over" onClick={startOver}>
              Start over
            </button>
          </p>
        )}

        <div className="slate-composer__row">
          {mobile ? (
            <span className="slate-composer__lbl" id={`${uid}-kind-lbl`}>
              Kind
            </span>
          ) : (
            <label className="slate-composer__lbl" htmlFor={`${uid}-kind`}>
              Kind
            </label>
          )}
          {mobile ? (
            <div
              className="slate-composer__kinds"
              role="radiogroup"
              aria-labelledby={`${uid}-kind-lbl`}
            >
              {kindOptions.map((k) => (
                <button
                  key={k}
                  type="button"
                  role="radio"
                  aria-checked={kind === k}
                  className={`slate-composer__kindchip${kind === k ? " is-on" : ""}`}
                  data-kind={k}
                  disabled={editing}
                  onClick={() => byHand(setKind)(k)}
                >
                  {glyphForKind(k).word.toLowerCase()}
                </button>
              ))}
            </div>
          ) : (
          <select
            id={`${uid}-kind`}
            className="slate-composer__kind"
            value={kind}
            // An edit must carry the target's kind (400 `kind-mismatch`).
            disabled={editing}
            onChange={(e) => byHand(setKind)(e.target.value as SlateKind)}
          >
            {kindOptions.map((k) => (
              <option key={k} value={k}>
                {glyphForKind(k).word.toLowerCase()}
              </option>
            ))}
          </select>
          )}
        </div>

        <div className="slate-composer__row">
          <label className="slate-composer__lbl" htmlFor={`${uid}-line`}>
            Line
          </label>
          <input
            id={`${uid}-line`}
            ref={lineRef}
            className="slate-composer__line"
            value={line}
            maxLength={LINE_MAX * 2}
            placeholder={
              kind === "ask" ? "what you need to know?" : "one line, 200 characters"
            }
            onChange={(e) => byHand(setLine)(e.target.value)}
          />
          <span
            className={`slate-composer__count${overLine ? " is-over" : ""}`}
            aria-live="polite"
          >
            {line.length}/{LINE_MAX}
          </span>
        </div>
        {foundNoRef && line.trim().length > 0 && (
          <p className="slate-composer__hint" role="alert">
            a found needs a ref (path:… · kb:… · mem:… · post:#n); post it as an idea if it is a guess
          </p>
        )}
        {askNoQuestion && (
          <p className="slate-composer__hint" role="alert">
            An ask has to be a question. End it with a “?”.
          </p>
        )}

        <div className="slate-composer__row">
          <label className="slate-composer__lbl" htmlFor={`${uid}-topic`}>
            Topic
          </label>
          <input
            id={`${uid}-topic`}
            className="slate-composer__topic"
            value={topic}
            list={`${uid}-topics`}
            placeholder="optional — one per post"
            onChange={(e) => byHand(setTopic)(e.target.value)}
          />
          <datalist id={`${uid}-topics`}>
            {topics.map((t) => (
              <option key={t} value={t} />
            ))}
          </datalist>
        </div>

        {kind === "ask" && (
          <div className="slate-composer__row">
            <label className="slate-composer__lbl" htmlFor={`${uid}-to`}>
              To
            </label>
            <select
              id={`${uid}-to`}
              className="slate-composer__to"
              value={to}
              onChange={(e) => byHand(setTo)(e.target.value)}
            >
              {(ASK_TO_OPTIONS.includes(to) ? ASK_TO_OPTIONS : [...ASK_TO_OPTIONS, to]).map((t) => (
                <option key={t} value={t}>
                  {t}
                </option>
              ))}
            </select>
          </div>
        )}

        {/* Everything below is DESKTOP-ONLY (rules matrix "Mobile"). */}
        {!mobile && needsSubject && (
          <div className="slate-composer__row">
            <label className="slate-composer__lbl" htmlFor={`${uid}-subject`}>
              Subject
            </label>
            <input
              id={`${uid}-subject`}
              className="slate-composer__subject"
              value={subject}
              placeholder="the path or area you are claiming"
              onChange={(e) => byHand(setSubject)(e.target.value)}
            />
          </div>
        )}

        {!mobile && kind === "tried" && (
          <div className="slate-composer__row">
            <label className="slate-composer__lbl" htmlFor={`${uid}-failed`}>
              Failed
            </label>
            <input
              id={`${uid}-failed`}
              className="slate-composer__failed"
              value={failed}
              placeholder="what went wrong — the do-not-retry cue"
              onChange={(e) => byHand(setFailed)(e.target.value)}
            />
          </div>
        )}

        {!mobile && (
          <div className="slate-composer__row">
            <label className="slate-composer__lbl" htmlFor={`${uid}-refs`}>
              Refs
            </label>
            <input
              id={`${uid}-refs`}
              className="slate-composer__refs"
              value={refsText}
              placeholder="path:… kb:<kb>/<id> post:#12 session:… (space separated, max 8)"
              onChange={(e) => byHand(setRefsText)(e.target.value)}
            />
            <span className={`slate-composer__count${overRefs ? " is-over" : ""}`}>
              {refs.length}/{REFS_MAX}
            </span>
          </div>
        )}
        {!mobile && refs.length > 0 && (
          <ul className="slate-composer__chips">
            {refs.map((r) => (
              <li key={r} className="slate-ref">
                {r}
              </li>
            ))}
          </ul>
        )}

        {!mobile && (
          <div className="slate-composer__body">
            {/* Invariant #22 — the CM6 composer keeps a hidden mirror
                <textarea> carrying this aria label + the value; the e2e
                spec drives the composer through it. */}
            <LazyMarkdownEditor
              value={body}
              onChange={editBody}
              ariaLabel="board post body"
              textareaClassName="slate-composer__mirror"
              placeholder="optional — 2,000 characters. A ```mermaid fence draws."
              onSubmit={() => {
                if (canSubmit) void submit(new Event("submit") as unknown as React.FormEvent);
              }}
            />
            <span className={`slate-composer__count${overBody ? " is-over" : ""}`}>
              {body.length}/{BODY_MAX}
            </span>
          </div>
        )}

        <footer className="slate-composer__acts">
          <button type="button" className="slate-composer__cancel" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            className="slate-composer__go"
            disabled={!canSubmit}
          >
            {mobile && <Icon.Send aria-hidden="true" />}
            {editing ? "Rewrite" : "Post"}
          </button>
        </footer>
      </form>
  );

  if (!mobile) return form;
  return (
    <Sheet
      open={open}
      detent={detent}
      onDetentChange={setDetent}
      onClose={onClose}
      title="Write on the board"
      titleHidden
      slim
      peek="fit"
      full="85dvh"
      initialFocus={lineRef}
    >
      {form}
    </Sheet>
  );
}
