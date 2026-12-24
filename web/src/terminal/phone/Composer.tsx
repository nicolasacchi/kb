// T18 — the native composer: a real <textarea> for the phone.
//
// xterm's hidden textarea has an Android IME bug (xterm.js issue 3600) and no
// autocorrect or dictation, so a phone types into THIS textarea instead and
// the text is pasted into the session (`planSend.ts` decides which calls).
// It is the ONLY focus-taking element of the Drive UI. Enter is never
// implied: it follows only a plain paste, and the runner still waits for a
// quiet pane and the server still refuses it while the session is blocked.
// Focusing, typing and the soft keyboard opening or closing never resize the
// pty (nothing here calls take-size or resize).

import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactElement } from "react";
import { createPortal } from "react-dom";
import { Icon } from "@kb/ui/icons";
import { toast } from "../../lib/toast";
import { tellOnce } from "../inputLine";
import { DriveError, sendText, type Drive } from "./driveApi";
import { UPLOAD_TYPES, pastedPictureFiles, uploadImage, uploadRefusal } from "../upload";
import { CAPTION, planSend } from "./planSend";
import { IconBtn } from "./IconBtn";
import { QuickReplies } from "./QuickReplies";

/** PHUI-TERM: the one-line composer's textarea grows from one 44 px line to this many px, then scrolls. */
export const COMPOSER_MIN_PX = 44;
export const COMPOSER_MAX_PX = 120;

/** A draft is kept per terminal for a day (client UI state, never terminal bytes). */
export const DRAFT_TTL_MS = 24 * 3600 * 1000;
/** Quiet time before a typed draft is written to storage. */
export const DRAFT_DEBOUNCE_MS = 300;
const DRAFT_PREFIX = "kb.term.draft.";
const draftKey = (termId: string): string => `${DRAFT_PREFIX}${termId}`;

/**
 * Remove every expired or unreadable draft of the `kb.term.draft.` family (any
 * terminal's): a draft of a terminal that is never opened again is otherwise
 * never swept. Other keys are never touched. Drafts are plaintext in
 * localStorage (docs/kb-term.md says so).
 */
export function sweepDrafts(now: number = Date.now()): void {
  try {
    const stale: string[] = [];
    for (let i = 0; i < localStorage.length; i += 1) {
      const k = localStorage.key(i);
      if (k === null || !k.startsWith(DRAFT_PREFIX)) continue;
      try {
        const v = JSON.parse(localStorage.getItem(k) ?? "null") as { t?: unknown; at?: unknown } | null;
        if (v === null || typeof v.t !== "string" || typeof v.at !== "number" || now - v.at > DRAFT_TTL_MS) stale.push(k);
      } catch {
        stale.push(k);
      }
    }
    for (const k of stale) localStorage.removeItem(k);
  } catch {
    // storage blocked: nothing to sweep
  }
}

export function loadDraft(termId: string): string {
  try {
    const raw = localStorage.getItem(draftKey(termId));
    if (raw === null) return "";
    const v = JSON.parse(raw) as { t?: unknown; at?: unknown };
    if (typeof v.t !== "string" || typeof v.at !== "number" || Date.now() - v.at > DRAFT_TTL_MS) {
      localStorage.removeItem(draftKey(termId));
      return "";
    }
    return v.t;
  } catch {
    return "";
  }
}

export function saveDraft(termId: string, text: string): void {
  try {
    if (text === "") localStorage.removeItem(draftKey(termId));
    else localStorage.setItem(draftKey(termId), JSON.stringify({ t: text, at: Date.now() }));
  } catch {
    // storage full or blocked: the draft just does not survive
  }
}

export interface ComposerProps {
  drive: Drive;
  /** The pane's `bracket_paste_flag`; null while the terminal row is unknown. */
  bracketPaste: boolean | null;
  /** The bound session is blocked on the operator (beat-derived). */
  blocked: boolean;
  /** A session is bound to this terminal (else Enter cannot be judged and stays off). */
  bound: boolean;
  caption: string | null;
  onCaption: (text: string | null) => void;
  /** Something was written to the session: a message, a paste or a picture's path. */
  onTyped?: () => void;
  /** PHONEMIN2: the draft or a quick reply was SENT (not an attach): the Long sheet closes on this only. */
  onSent?: () => void;
  /**
   * The element the quick replies render into: the dock's replies slot (portrait, above the key bar) or the key
   * bar's reply host (a landscape phone). Null: in place, inside the form (the Long message sheet, tests).
   */
  repliesHost?: HTMLElement | null;
  /** PHUI-TERM: the replies live in the key row (landscape), so they are never hidden by the soft keyboard. */
  repliesInKeys?: boolean;
  /** PHUI-TERM: the dock's guard line. Null: the guard text renders in place, first in the form. */
  guardHost?: HTMLElement | null;
}

const EXT: Record<string, string> = {
  "image/png": "png",
  "image/jpeg": "jpg",
  "image/gif": "gif",
  "image/webp": "webp",
};

/** The chip text for a stored picture: `image-<first 8 of sha>.<ext>`. */
export function imageChip(sha256: string, mime: string): string {
  return `image-${sha256.slice(0, 8)}.${EXT[mime] ?? "img"}`;
}

export function Composer(props: ComposerProps) {
  const { drive, bracketPaste, blocked, bound, caption, onCaption, onTyped, onSent, repliesHost = null, repliesInKeys = false, guardHost = null } = props;
  const hintId = useId();
  const taRef = useRef<HTMLTextAreaElement | null>(null);
  const [text, setText] = useState(() => loadDraft(drive.termId));
  const [busy, setBusy] = useState(false);
  const [chip, setChip] = useState<string | null>(null);
  const fileRef = useRef<HTMLInputElement | null>(null);
  // A picture upload is in flight (a ref: two pastes can land before a re-render).
  const attaching = useRef(false);
  useEffect(() => sweepDrafts(), []);
  // One line to start, then it grows with the text up to COMPOSER_MAX_PX (a browser without `field-sizing`).
  useLayoutEffect(() => {
    const el = taRef.current;
    if (!el) return;
    el.style.height = "auto";
    const h = Math.min(COMPOSER_MAX_PX, Math.max(COMPOSER_MIN_PX, el.scrollHeight));
    el.style.height = `${h}px`;
  }, [text]);

  // The draft write is debounced (a keystroke must not hit localStorage), is
  // flushed on unmount / pagehide / hidden so a close or reload keeps the text,
  // and an emptied draft removes the key at once. `saved` is what storage holds,
  // so an untouched restored draft is never re-stamped (its TTL stays honest).
  const latest = useRef({ termId: drive.termId, text });
  const saved = useRef(text);
  useEffect(() => {
    latest.current = { termId: drive.termId, text };
    if (text === "") {
      saveDraft(drive.termId, "");
      saved.current = "";
      return;
    }
    const t = setTimeout(() => {
      saveDraft(drive.termId, text);
      saved.current = text;
    }, DRAFT_DEBOUNCE_MS);
    return () => clearTimeout(t);
  }, [drive.termId, text]);
  useEffect(() => {
    const flush = (): void => {
      const { termId, text: cur } = latest.current;
      if (cur === saved.current) return;
      saveDraft(termId, cur);
      saved.current = cur;
    };
    const onVis = (): void => {
      if (document.visibilityState === "hidden") flush();
    };
    window.addEventListener("pagehide", flush);
    document.addEventListener("visibilitychange", onVis);
    return () => {
      window.removeEventListener("pagehide", flush);
      document.removeEventListener("visibilitychange", onVis);
      flush();
    };
  }, []);

  // `override` is a quick reply: the same plan and calls, but the draft is left alone.
  const send = async (override?: string): Promise<void> => {
    const body = override ?? text;
    const plan = planSend(body, { harness: drive.harness, bracketPaste, blocked });
    if (plan.kind === "empty") return;
    if (plan.kind === "refuse") {
      onCaption(CAPTION.refuse);
      return;
    }
    setBusy(true);
    onCaption(null);
    try {
      // Enter only for a plain paste, and only when a session is bound (an
      // unbound terminal's blocked state is unknown, so Enter stays off).
      const enter = plan.kind === "paste-enter" && bound;
      const r = await sendText(drive, plan.text, { enter });
      if (r.kind === "declined") return;
      if (override === undefined) setText("");
      onTyped?.();
      onSent?.();
      if (r.kind === "pasted-not-sent") {
        // The text IS in the pane: clear it, say so, and offer no resend.
        onCaption(CAPTION.pastedNotSent(r.detail));
        if (!r.conflict) toast.err(r.detail);
      } else if (plan.kind === "paste-only") {
        onCaption(CAPTION.pastedOnly);
      } else if (plan.kind === "paste-then-hold") {
        onCaption(CAPTION.holding);
      } else if (!bound) {
        onCaption(CAPTION.unbound);
      }
    } catch (e) {
      // Nothing was written: the text stays. A refused multi-line paste is
      // the one failure with its own words; the rest is a toast (invariant #32).
      if (e instanceof DriveError && e.type === "urn:kb:errors:terminal-refused") {
        onCaption(CAPTION.refuse);
      } else if (tellOnce(e)) {
        toast.err(e instanceof DriveError ? e.detail : "Could not reach the terminal");
      }
    } finally {
      setBusy(false);
    }
  };

  // `dropped` = further pictures of the same multi-file paste that are NOT attached.
  const attach = async (file: File, dropped = 0): Promise<void> => {
    if (attaching.current || busy) {
      onCaption(CAPTION.attachBusy);
      return;
    }
    const refusal = uploadRefusal(file);
    if (refusal !== null) {
      toast.err(refusal);
      return;
    }
    attaching.current = true;
    setBusy(true);
    try {
      const stored = await uploadImage(drive.termId, file);
      // The path is PASTED (never entered): the harness reads the file by path.
      const r = await sendText(drive, stored.path, { enter: false });
      if (r.kind === "sent") {
        onTyped?.();
        setChip(imageChip(stored.sha256, stored.mime));
        onCaption(dropped > 0 ? `${CAPTION.pastedOnly} ${CAPTION.extraDropped(dropped)}` : CAPTION.pastedOnly);
      }
    } catch (e) {
      if (tellOnce(e)) toast.err(e instanceof DriveError ? e.detail : "Could not send the picture");
    } finally {
      attaching.current = false;
      setBusy(false);
    }
  };

  // Buttons act on click but never take focus on press: the textarea keeps it
  // (and so the soft keyboard stays up).
  const keepFocus = {
    onPointerDown: (e: { preventDefault(): void }) => e.preventDefault(),
    onMouseDown: (e: { preventDefault(): void }) => e.preventDefault(),
  };

  const shownCaption = caption ?? (bound ? null : CAPTION.unbound);
  // PHUI-TERM: the guard text is a visible one-line status ABOVE the composer (never a tooltip). The dock hands
  // over a slot above the replies; without one it is the first thing in the form.
  const guard: ReactElement | null =
    shownCaption !== null ? (
      // `data-standing`: this sentence stays for as long as no session is bound (drive.css: where the room is short
      // it is only announced).
      <div className="kb-drive__caption" data-testid="kb-drive-caption" data-standing={shownCaption === CAPTION.unbound ? "" : undefined} role="status">
        {shownCaption}
      </div>
    ) : null;
  return (
    <form
      className="kb-drive__composer"
      data-testid="kb-drive-composer"
      onSubmit={(e) => {
        e.preventDefault();
        void send();
      }}
    >
      {guard && guardHost ? createPortal(guard, guardHost) : guard}
      <QuickReplies
        onSend={(t) => void send(t)}
        disabled={busy}
        host={repliesHost}
        harness={drive.harness}
        pending={blocked}
        inKeys={repliesInKeys}
      />
      {chip !== null ? (
        <div className="kb-drive__attached" data-testid="kb-drive-attached">
          <span className="kb-drive__chip" data-testid="kb-drive-chip">
            {chip}
          </span>
          <IconBtn
            className="kb-drive__key kb-drive__chip-x"
            testId="kb-drive-chip-x"
            label="Dismiss attachment"
            icon={<Icon.X aria-hidden="true" />}
            {...keepFocus}
            onClick={() => setChip(null)}
          />
        </div>
      ) : null}
      <div className="kb-drive__composer-line">
        <IconBtn
          className="kb-drive__key"
          testId="kb-drive-attach"
          label="Attach a picture"
          icon={<Icon.Paperclip aria-hidden="true" />}
          disabled={busy}
          {...keepFocus}
          onClick={() => fileRef.current?.click()}
        />
        <input
          ref={fileRef}
          type="file"
          hidden
          data-testid="kb-drive-file"
          accept={UPLOAD_TYPES.join(",")}
          onChange={(e) => {
            const f = e.target.files?.[0];
            // Reset so the same picture can be picked again.
            e.target.value = "";
            if (f) void attach(f);
          }}
        />
        <textarea
          ref={taRef}
          className="kb-drive__input"
          data-testid="kb-drive-input"
          aria-label="Message to the terminal"
          aria-describedby={hintId}
          placeholder="Message"
          rows={1}
          enterKeyHint="send"
          autoCapitalize="sentences"
          autoCorrect="on"
          spellCheck
          value={text}
          onChange={(e) => setText(e.target.value)}
          onPaste={(e) => {
            // A pasted picture (no text on the clipboard) is uploaded like a picked one.
            // One picture at a time: the rest of a multi-file paste is dropped, and the status says so.
            const [first, ...rest] = pastedPictureFiles(e.clipboardData);
            if (first === undefined) return;
            e.preventDefault();
            void attach(first, rest.length);
          }}
          onKeyDown={(e) => {
            // A hardware keyboard: Ctrl/Cmd+Enter sends. Plain Enter is a newline.
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
              e.preventDefault();
              void send();
            }
          }}
        />
        <span id={hintId} className="kb-drive__sr">
          Enter adds a new line. Use Send to send.
        </span>
        <IconBtn
          type="submit"
          className="kb-drive__send"
          testId="kb-drive-send"
          label="Send"
          icon={<Icon.Send aria-hidden="true" />}
          disabled={busy}
          {...keepFocus}
        />
      </div>
    </form>
  );
}
