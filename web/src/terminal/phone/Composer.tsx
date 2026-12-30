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

import { useEffect, useId, useImperativeHandle, useLayoutEffect, useRef, useState, type ReactElement, type Ref } from "react";
import { createPortal } from "react-dom";
import { Icon } from "@kb/ui/icons";
import { toast } from "../../lib/toast";
import { tellOnce } from "../inputLine";
import { agentName, isPlainCommand } from "../harnessCaps";
import { DriveError, sendKeys, sendText, type Drive, type SendTextResult } from "./driveApi";
import { UPLOAD_TYPES, isPicture, pastedAnyFiles, pastedPictureFiles, uploadImage, uploadRefusal } from "../upload";
import { fetchTransport, fileRefusal, uploadFile } from "../files/filesApi";
import { loadAlong, saveAlong, withWords } from "./along";
import { CAPTION, planSend } from "./planSend";
import { WHEN_DONE_LABEL, WHEN_DONE_TITLE } from "../prompts/whenDone";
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

/** What the host of a composer without its terminal does with it. */
export interface ComposerHandle {
  /** Add `text` to the message, apart from what is there. The focus stays where it is. */
  insert(text: string): void;
  /** Take the keyboard and add `text` as if it was typed. */
  type(text: string): void;
  /** Send `text` as a quick reply is sent: the message being written stays. */
  send(text: string): void;
  focus(): void;
  /** Upload these files and paste their paths into the prompt (never Enter). */
  attachFiles(files: File[]): void;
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
  /**
   * PHONEMIN2: the draft or a quick reply was SENT (not an attach): the Long sheet closes on this only.
   * `entered` is false when the text stands in the prompt and its Enter did not go.
   */
  onSent?: (entered: boolean) => void;
  /** Nothing was sent and the text stays: the host says why beside the message. Absent: a toast says it. */
  onFailed?: (why: string) => void;
  /** What the text field is called. Absent: it says who reads the message. */
  label?: string;
  /**
   * The element the quick replies render into: the dock's replies slot (portrait, above the key bar) or the key
   * bar's reply host (a landscape phone). Null: in place, inside the form (the Long message sheet, tests).
   */
  repliesHost?: HTMLElement | null;
  /** PHUI-TERM: the replies live in the key row (landscape), so they are never hidden by the soft keyboard. */
  repliesInKeys?: boolean;
  /** PHUI-TERM: the dock's guard line. Null: the guard text renders in place, first in the form. */
  guardHost?: HTMLElement | null;
  /**
   * The terminal is not on the page (its conversation is shown alone), so nothing is left in a prompt or typed
   * into a question that nobody sees: a command that opens no menu is run, and any other text that must not be
   * entered by itself is handed to this, which opens the terminal with it.
   */
  openWith?: (text: string) => void;
  /** Enter sends and Shift+Enter makes a new line, as in the terminal itself (a desktop keyboard). */
  enterSends?: boolean;
  /**
   * While the agent works: "Send when done" beside Send. Keeps the message until then; resolves to null once it is
   * kept, else to why it cannot wait (`prompts/whenDone.ts`). Absent: not offered.
   */
  hold?: (text: string) => Promise<string | null>;
  handleRef?: Ref<ComposerHandle>;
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
  const { drive, bracketPaste, blocked, bound, caption, onCaption, onTyped, onSent, onFailed, repliesHost = null, repliesInKeys = false, guardHost = null, openWith, enterSends = false, hold } = props;
  const hintId = useId();
  const taRef = useRef<HTMLTextAreaElement | null>(null);
  const [text, setText] = useState(() => loadDraft(drive.termId));
  const [busy, setBusy] = useState(false);
  const [chip, setChip] = useState<string | null>(null);
  const [along, setAlong] = useState(() => loadAlong(drive.termId));
  const toggleAlong = (word: string): void => {
    const next = along.includes(word) ? along.filter((w) => w !== word) : [...along, word];
    setAlong(next);
    saveAlong(drive.termId, next);
  };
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

  /** The draft goes now: this composer may be off the page before it renders again, and would keep it. */
  const dropDraft = (): void => {
    setText("");
    latest.current = { termId: drive.termId, text: "" };
    saved.current = "";
    saveDraft(drive.termId, "");
  };

  /** Run a command: its text alone runs nothing (the runner refuses the composer's Enter after it), the named key does. */
  const runCommand = async (command: string): Promise<SendTextResult> => {
    const r = await sendText(drive, command, { enter: false, toPrompt: true });
    if (r.kind !== "sent") return r;
    try {
      await sendKeys(drive, ["Enter"]);
      return r;
    } catch (e) {
      return { kind: "pasted-not-sent", detail: e instanceof DriveError ? e.detail : "could not reach the terminal", conflict: false };
    }
  };

  // A send that is on its way (a ref: a second Enter can come before the next render).
  const sending = useRef(false);
  // `override` is a quick reply: the same plan and calls, but the draft is left alone.
  const send = async (override?: string): Promise<void> => {
    if (sending.current) return;
    // What is typed while the agent asks is an answer: nothing goes along with it.
    const body = blocked ? (override ?? text) : withWords(override ?? text, along);
    const plan = planSend(body, { harness: drive.harness, bracketPaste, blocked });
    if (plan.kind === "empty") return;
    if (openWith !== undefined && blocked) {
      onCaption(CAPTION.answerFirst);
      return;
    }
    if (plan.kind === "refuse") {
      onCaption(CAPTION.refuse);
      return;
    }
    // A picture's path stands in the prompt already: a command after it would be no command.
    const command = openWith !== undefined && bound && chip === null && plan.kind === "paste-only" && isPlainCommand(drive.harness, plan.text);
    if (openWith !== undefined && !command && (plan.kind === "paste-only" || !bound)) {
      if (override === undefined) dropDraft();
      openWith(plan.text);
      return;
    }
    sending.current = true;
    setBusy(true);
    onCaption(null);
    try {
      // Enter only for a plain paste, and only when a session is bound (an
      // unbound terminal's blocked state is unknown, so Enter stays off).
      const enter = plan.kind === "paste-enter" && bound;
      const r = command ? await runCommand(plan.text.trim()) : await sendText(drive, plan.text, { enter });
      if (r.kind === "declined") return;
      // Before the host hears of it: it may take this composer off the page at once.
      if (override === undefined) dropDraft();
      // Under a conversation the note says "with your next message", and this was it.
      if (openWith !== undefined) setChip(null);
      onTyped?.();
      onSent?.(r.kind === "sent" && (command || enter));
      if (r.kind === "pasted-not-sent") {
        // The text IS in the pane: clear it, say so, and offer no resend.
        onCaption(openWith === undefined ? CAPTION.pastedNotSent(r.detail) : CAPTION.unseenNotSent(r.detail));
        if (!r.conflict) toast.err(r.detail);
      } else if (command) {
        onCaption(null);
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
      } else {
        const why = e instanceof DriveError ? e.detail : "Could not reach the terminal";
        if (onFailed !== undefined) onFailed(why);
        else if (tellOnce(e)) toast.err(why);
      }
    } finally {
      sending.current = false;
      setBusy(false);
    }
  };

  const holdBack = async (): Promise<void> => {
    if (hold === undefined || sending.current || text.trim() === "") return;
    sending.current = true;
    setBusy(true);
    onCaption(null);
    try {
      const why = await hold(withWords(text, along));
      if (why !== null) {
        onCaption(why);
        return;
      }
      dropDraft();
      // A picture's path stands in the prompt already: the message comes behind it.
      setChip(null);
      onSent?.(false);
    } finally {
      sending.current = false;
      setBusy(false);
    }
  };

  useImperativeHandle(props.handleRef, () => ({
    insert: (more) => setText((cur) => (cur.trim() === "" ? more : `${cur}${/\s$/.test(cur) ? "" : " "}${more}`)),
    type: (more) => {
      taRef.current?.focus();
      setText((cur) => cur + more);
    },
    send: (t) => void send(t),
    focus: () => taRef.current?.focus(),
    attachFiles: (files) => void attachFiles(files),
  }));

  /** False, and the caption says why, when nothing can be attached now. */
  const mayAttach = (busyCaption: string): boolean => {
    if (attaching.current || busy) {
      onCaption(busyCaption);
      return false;
    }
    if (openWith !== undefined && blocked) {
      onCaption(CAPTION.answerFirst);
      return false;
    }
    return true;
  };

  /** Upload one after the other, then paste the paths of those that went. `several`: a failed upload names its file. */
  const deliver = async (files: File[], several: boolean, dropped: number): Promise<void> => {
    attaching.current = true;
    setBusy(true);
    const failed = (e: unknown, file: File, named: boolean): void => {
      const why = e instanceof DriveError ? e.detail : isPicture(file) ? "Could not send the picture" : "Could not send the file";
      if (tellOnce(e)) toast.err(named ? `${file.name} was not taken: ${why}` : why);
    };
    try {
      const done: Array<{ path: string; chip: string; picture: boolean }> = [];
      for (const file of files) {
        try {
          if (isPicture(file)) {
            const stored = await uploadImage(drive.termId, file);
            done.push({ path: stored.path, chip: imageChip(stored.sha256, stored.mime), picture: true });
          } else {
            const stored = await uploadFile(drive.termId, file, { transport: fetchTransport });
            done.push({ path: stored.path, chip: file.name, picture: false });
          }
        } catch (e) {
          failed(e, file, several);
        }
      }
      if (done.length === 0) return;
      // The paths are PASTED (never entered): the harness reads the files by path.
      const r = await sendText(drive, done.map((d) => d.path).join(" "), { enter: false, toPrompt: true });
      if (r.kind === "sent") {
        onTyped?.();
        const pictures = done.every((d) => d.picture);
        setChip(done.length === 1 ? done[0].chip : `${done.length} ${pictures ? "pictures" : "files"}`);
        const said = openWith === undefined ? (pictures ? CAPTION.pastedOnly : CAPTION.filePasted) : pictures ? CAPTION.pictureWaits : CAPTION.fileWaits;
        onCaption(dropped > 0 ? `${said} ${CAPTION.extraDropped(dropped)}` : said);
      }
    } catch (e) {
      // The paste of all the paths: no one file's failure.
      failed(e, files[0], false);
    } finally {
      attaching.current = false;
      setBusy(false);
    }
  };

  // The picker and a pasted picture. `dropped` = further pictures of the same multi-file paste that are NOT attached.
  const attach = async (file: File, dropped = 0): Promise<void> => {
    if (!mayAttach(CAPTION.attachBusy)) return;
    const refusal = uploadRefusal(file);
    if (refusal !== null) {
      toast.err(refusal);
      return;
    }
    await deliver([file], false, dropped);
  };

  // Dropped files, and a paste with a file that is no picture: each takes its own door.
  const attachFiles = async (files: File[]): Promise<void> => {
    if (files.length === 0 || !mayAttach(CAPTION.fileBusy)) return;
    const several = files.length > 1;
    const taken = files.filter((file) => {
      const refusal = isPicture(file) ? uploadRefusal(file) : fileRefusal(file);
      if (refusal !== null) toast.err(several ? `${file.name} was not taken: ${refusal}` : refusal);
      return refusal === null;
    });
    if (taken.length > 0) await deliver(taken, several, 0);
  };

  // Buttons act on click but never take focus on press: the textarea keeps it
  // (and so the soft keyboard stays up).
  const keepFocus = {
    onPointerDown: (e: { preventDefault(): void }) => e.preventDefault(),
    onMouseDown: (e: { preventDefault(): void }) => e.preventDefault(),
  };

  const unbound = openWith === undefined ? CAPTION.unbound : CAPTION.unlinked;
  const shownCaption = caption ?? (bound ? null : unbound);
  // PHUI-TERM: the guard text is a visible one-line status ABOVE the composer (never a tooltip). The dock hands
  // over a slot above the replies; without one it is the first thing in the form.
  const guard: ReactElement | null =
    shownCaption !== null ? (
      // `data-standing`: this sentence stays for as long as no session is bound (drive.css: where the room is short
      // it is only announced).
      <div className="kb-drive__caption" data-testid="kb-drive-caption" data-standing={shownCaption === unbound ? "" : undefined} role="status">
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
        along={along}
        onAlong={toggleAlong}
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
          aria-label={props.label ?? (openWith === undefined ? "Message to the terminal" : `Message to ${agentName(drive.harness)}`)}
          aria-describedby={hintId}
          placeholder={along.length === 0 ? "Message" : `Message, with: ${along.join(" ")}`}
          rows={1}
          enterKeyHint="send"
          autoCapitalize="sentences"
          autoCorrect="on"
          spellCheck
          value={text}
          onChange={(e) => setText(e.target.value)}
          onPaste={(e) => {
            // A file that is no picture (and no text on the clipboard) goes the way a dropped one does.
            const all = pastedAnyFiles(e.clipboardData);
            if (all.some((f) => !f.type.startsWith("image/"))) {
              e.preventDefault();
              void attachFiles(all);
              return;
            }
            // A pasted picture (no text on the clipboard) is uploaded like a picked one.
            // One picture at a time: the rest of a multi-file paste is dropped, and the status says so.
            const [first, ...rest] = pastedPictureFiles(e.clipboardData);
            if (first === undefined) return;
            e.preventDefault();
            void attach(first, rest.length);
          }}
          onKeyDown={(e) => {
            // A hardware keyboard: Ctrl/Cmd+Enter sends. Plain Enter is a newline, unless `enterSends`; one that
            // chooses a word of an input method is neither.
            const plain = enterSends && !e.shiftKey && !e.altKey && !e.nativeEvent.isComposing;
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey || plain)) {
              e.preventDefault();
              void send();
            }
          }}
        />
        <span id={hintId} className="kb-drive__sr">
          {enterSends ? "Enter sends. Shift and Enter add a new line." : "Enter adds a new line. Use Send to send."}
        </span>
        {hold !== undefined ? (
          <IconBtn
            className="kb-drive__key"
            testId="kb-drive-when-done"
            label={WHEN_DONE_LABEL}
            titleText={WHEN_DONE_TITLE}
            icon={<Icon.Clock aria-hidden="true" />}
            disabled={busy}
            {...keepFocus}
            onClick={() => void holdBack()}
          />
        ) : null}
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
