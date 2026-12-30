// T18 — the native composer: a real <textarea> for the phone.
//
// xterm's hidden textarea has an Android IME bug (xterm.js issue 3600) and no
// autocorrect or dictation, so a phone types into THIS textarea instead and
// the text is pasted into the session (`planSend.ts` decides which calls).
// It is the ONLY focus-taking element of the Drive UI. Enter is never
// implied: it follows only a plain paste, and the server still refuses it while
// the session is blocked.
// Focusing, typing and the soft keyboard opening or closing never resize the
// pty (nothing here calls take-size or resize).

import { useContext, useEffect, useId, useImperativeHandle, useLayoutEffect, useRef, useState, type ReactElement, type Ref } from "react";
import { createPortal } from "react-dom";
import { QueryClientContext } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { dismissToast, toast } from "../../lib/toast";
import { attachFiles, filesLabel, filesOnTheWay, namePasted, useFilesOnTheWay, writtenSentence } from "../attach/attach";
import { composerOf } from "../composeHere";
import { asksNow, liveRowOf } from "../needs/stillAsking";
import { tellOnce } from "../inputLine";
import { agentName, isPlainCommand } from "../harnessCaps";
import { DriveError, sendKeys, sendText, type Drive, type SendTextResult } from "./driveApi";
import { pastedAnyFiles } from "../upload";
import { loadAlong, saveAlong, withWords } from "./along";
import { CAPTION, planSend } from "./planSend";
import { forgetSent, watchSent, type TurnFacts } from "./sendTaken";
import { WHEN_DONE_LABEL, WHEN_DONE_TITLE } from "../prompts/whenDone";
import { IconBtn } from "./IconBtn";
import { QuickReplies } from "./QuickReplies";

/** PHUI-TERM: the one-line composer's textarea grows from one 44 px line to this many px, then scrolls. */
export const COMPOSER_MIN_PX = 44;
export const COMPOSER_MAX_PX = 120;

/** The message field went before its message did. */
export const NOT_SENT = "Your message was not sent.";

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
  /** Take the keyboard and add `text` (a quote) behind what is written: on a line of its own, or `inline`. */
  quote(text: string, inline: boolean): void;
  /** Send `text` as a quick reply is sent: the message being written stays. */
  send(text: string): void;
  focus(): void;
  /** Upload these files and write them on the prompt (never Enter). */
  attachFiles(files: File[]): void;
  /** `count` files were written on the prompt by another way: the chip shows them until the next message goes. */
  attached(label: string, count: number): void;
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
  /** Something was written to the session: a message, a paste or the files of one. */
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

export function Composer(props: ComposerProps) {
  const { drive, bracketPaste, blocked, bound, caption, onCaption, onTyped, onSent, onFailed, repliesHost = null, repliesInKeys = false, guardHost = null, openWith, enterSends = false, hold } = props;
  const hintId = useId();
  const taRef = useRef<HTMLTextAreaElement | null>(null);
  /** The next text puts the caret behind it. */
  const toEnd = useRef(false);
  const [text, setText] = useState(() => loadDraft(drive.termId));
  const [busy, setBusy] = useState(false);
  /** The files that stand on the prompt, for the message that goes next. */
  const [chip, setChip] = useState<{ label: string; count: number } | null>(null);
  const addChip = (label: string, count: number): void =>
    setChip((cur) => (cur === null ? { label, count } : { label: `${cur.count + count} files`, count: cur.count + count }));
  // Tests mount this without a client: the lists of files then just do not refresh.
  const qc = useContext(QueryClientContext);
  const [along, setAlong] = useState(() => loadAlong(drive.termId));
  const toggleAlong = (word: string): void => {
    const next = along.includes(word) ? along.filter((w) => w !== word) : [...along, word];
    setAlong(next);
    saveAlong(drive.termId, next);
  };
  const fileRef = useRef<HTMLInputElement | null>(null);
  // The message waits for the files that are on their way, whoever chose them and also when this composer was away
  // meanwhile (the Long message sheet was closed and opened again). The writing does not wait.
  const uploading = useFilesOnTheWay(drive.termId);
  const onPage = useRef(true);
  useEffect(() => {
    onPage.current = true;
    return () => {
      onPage.current = false;
    };
  }, []);
  useEffect(() => sweepDrafts(), []);
  // The caption as it was last seen, to take back only our own sentence.
  const shown = useRef(caption);
  shown.current = caption;
  // One line to start, then it grows with the text up to COMPOSER_MAX_PX (a browser without `field-sizing`).
  useLayoutEffect(() => {
    const el = taRef.current;
    if (!el) return;
    el.style.height = "auto";
    const h = Math.min(COMPOSER_MAX_PX, Math.max(COMPOSER_MIN_PX, el.scrollHeight));
    el.style.height = `${h}px`;
    if (!toEnd.current) return;
    toEnd.current = false;
    el.setSelectionRange(el.value.length, el.value.length);
    el.scrollTop = el.scrollHeight;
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

  /**
   * The draft goes now: this composer may be off the page before it renders again, and would keep it. What was
   * written behind `sent` while that was on its way stays.
   */
  const dropDraft = (sent?: string): void => {
    const cur = latest.current.text;
    const rest = sent !== undefined && cur.length > sent.length && cur.startsWith(sent) ? cur.slice(sent.length).trimStart() : "";
    setText(rest);
    latest.current = { termId: drive.termId, text: rest };
    saved.current = rest;
    saveDraft(drive.termId, rest);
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

  /** The row of the terminal's session, as the page has it: nothing is asked for. */
  const liveRow = (): TurnFacts | undefined => liveRowOf(qc, drive.termId);

  /** A message was entered: see whether the agent takes it (`sendTaken.ts`). */
  const watchTaken = (sentText: string, before: TurnFacts | undefined): void => {
    if (qc === undefined) return;
    const termId = drive.termId;
    let said = "";
    let toasted: number | null = null;
    watchSent(termId, {
      harness: drive.harness,
      text: sentText,
      before,
      row: liveRow,
      listen: (changed) => qc.getQueryCache().subscribe(changed),
      say: (sentence) => {
        said = sentence;
        // The composer may have left the page, or stand for another terminal by now.
        if (onPage.current && latest.current.termId === termId) onCaption(sentence);
        else toasted = toast.info(sentence);
      },
      unsay: () => {
        if (toasted !== null) dismissToast(toasted);
        else if (shown.current === said) onCaption(null);
      },
    });
  };

  // A send that is on its way (a ref: a second Enter can come before the next render).
  const sending = useRef(false);
  // `override` is a quick reply: the same plan and calls, but the draft is left alone.
  const send = async (override?: string): Promise<void> => {
    if (sending.current) return;
    if (filesOnTheWay(drive.termId)) {
      onCaption(CAPTION.filesOnTheWay);
      return;
    }
    const words = override ?? text;
    if (words.trim() === "") return;
    // Held over the check too: a second Enter comes while the screen is read.
    sending.current = true;
    try {
      // Whether the agent asks now, not what its row said last. Known at once unless a question stands.
      let asks = asksNow(qc, drive.termId, blocked);
      if (typeof asks !== "boolean") {
        setBusy(true);
        asks = await asks;
        // It left the page, or stands for another terminal: a draft is kept for its own.
        if (!onPage.current || latest.current.termId !== drive.termId) {
          toast.info(NOT_SENT);
          return;
        }
      }
      await deliver(words, override === undefined, asks);
    } finally {
      sending.current = false;
      setBusy(false);
    }
  };

  const deliver = async (words: string, isDraft: boolean, asks: boolean): Promise<void> => {
    // What is typed while the agent asks is an answer: nothing goes along with it.
    const body = asks ? words : withWords(words, along);
    const plan = planSend(body, { harness: drive.harness, bracketPaste, blocked: asks });
    if (plan.kind === "empty") return;
    if (openWith !== undefined && asks) {
      onCaption(CAPTION.answerFirst);
      return;
    }
    if (plan.kind === "refuse") {
      onCaption(CAPTION.refuse);
      return;
    }
    // A file stands on the prompt already: a command after it would be no command.
    const command = openWith !== undefined && bound && chip === null && plan.kind === "paste-only" && isPlainCommand(drive.harness, plan.text);
    if (openWith !== undefined && !command && (plan.kind === "paste-only" || !bound)) {
      if (isDraft) dropDraft(words);
      openWith(plan.text);
      return;
    }
    setBusy(true);
    forgetSent(drive.termId);
    onCaption(null);
    // Before anything goes: by the answer the turn may have started.
    const before = liveRow();
    try {
      // Enter only for a plain paste, and only when a session is bound (an
      // unbound terminal's blocked state is unknown, so Enter stays off).
      const enter = plan.kind === "paste-enter" && bound;
      const r = command ? await runCommand(plan.text.trim()) : await sendText(drive, plan.text, { enter });
      if (r.kind === "declined") return;
      // Before the host hears of it: it may take this composer off the page at once.
      if (isDraft) dropDraft(words);
      // The files went with this message.
      setChip(null);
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
      } else {
        watchTaken(plan.text, before);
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
    }
  };

  const holdBack = async (): Promise<void> => {
    if (hold === undefined || sending.current || text.trim() === "") return;
    if (filesOnTheWay(drive.termId)) {
      onCaption(CAPTION.filesOnTheWay);
      return;
    }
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
      // The files stand on the prompt already: the message comes behind them.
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
    quote: (more, inline) => {
      taRef.current?.focus();
      toEnd.current = true;
      setText((cur) => {
        if (cur.trim() === "") return more;
        const apart = inline ? /\s$/.test(cur) : cur.endsWith("\n");
        return `${cur}${apart ? "" : inline ? " " : "\n"}${more}`;
      });
    },
    send: (t) => void send(t),
    focus: () => taRef.current?.focus(),
    attachFiles: (files) => void attach(files),
    attached: addChip,
  }));

  // Every way a file comes into this message: the paperclip, a paste, a drop on the panel. They are written on the
  // prompt, and the message goes behind them.
  const attach = async (files: File[]): Promise<void> => {
    if (files.length === 0) return;
    // The agent may have been answered since its row was read. Without the terminal the panel refuses a file by what
    // this check finds (`ConvPanel`).
    if (openWith !== undefined) {
      const known = asksNow(qc, drive.termId, blocked);
      if (typeof known === "boolean" ? known : await known) {
        onCaption(CAPTION.answerFirst);
        return;
      }
    }
    const { written } = await attachFiles(drive.termId, files, { harness: drive.harness, viewer: drive.viewer, qc });
    if (written.length === 0) return;
    const said = writtenSentence(drive.harness, written);
    if (!onPage.current) {
      // The composer is gone (the terminal is shown now, or another page): nobody sees its caption.
      toast.ok(said);
      return;
    }
    // Under a conversation the panel hears of every file that is written, by whatever door it came.
    if (composerOf(drive.termId) === null) addChip(filesLabel(written), written.length);
    onTyped?.();
    onCaption(said);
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
        disabled={busy || uploading}
        host={repliesHost}
        harness={drive.harness}
        pending={blocked}
        inKeys={repliesInKeys}
      />
      {chip !== null ? (
        <div className="kb-drive__attached" data-testid="kb-drive-attached">
          <span className="kb-drive__chip" data-testid="kb-drive-chip">
            {chip.label}
          </span>
        </div>
      ) : null}
      <div className="kb-drive__composer-line">
        <IconBtn
          className="kb-drive__key"
          testId="kb-drive-attach"
          label="Attach files"
          icon={<Icon.Paperclip aria-hidden="true" />}
          disabled={busy}
          {...keepFocus}
          onClick={() => fileRef.current?.click()}
        />
        <input
          ref={fileRef}
          type="file"
          multiple
          hidden
          data-testid="kb-drive-file"
          onChange={(e) => {
            const picked = Array.from(e.target.files ?? []);
            // Reset so the same file can be picked again.
            e.target.value = "";
            void attach(picked);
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
            const pasted = pastedAnyFiles(e.clipboardData);
            if (pasted.length === 0) return;
            e.preventDefault();
            void attach(namePasted(pasted));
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
            disabled={busy || uploading}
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
          disabled={busy || uploading}
          {...keepFocus}
        />
      </div>
    </form>
  );
}
