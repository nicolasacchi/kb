// EXEC - "Run here": run a shell command an answer shows on the terminal's machine.
//
// The second action of a shell code block, beside Run (ConvRun.tsx owns the block's control and
// composes this one into it). Run types the command into the agent; Run here does not go through
// the agent at all: the daemon runs the one command line on the terminal's host, in the terminal's
// launch folder, and answers with the output, which is shown under the block. The agent never sees
// it. It is offered only when the daemon says so (`terminal.exec` of `/api/identity`).
//
// The text is model-written, so it takes two clicks like Run: the first arms and shows the exact
// command and where it runs, the second sends. The two must be separate gestures (`useConfirmGuard`):
// a held key never activates the button, and a confirm inside the dwell after the arm is ignored.
// There is no cancel and no retry.
//
// What a block ran lives in the HOST's state (`useConvExecHost`), keyed by block: the list windows
// its rows, and a row that scrolls out must find its running command or its output again when it
// comes back. It is React state only: nothing is stored and nothing enters the query cache.

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent,
  type ReactElement,
  type RefObject,
} from "react";
import { Icon } from "@kb/ui/icons";
import type { TermExecReply } from "../../api/generated/TermExecReply";
import { TERM_EXEC_DISABLED_TYPE, termExec, type TermExecShell } from "../../api/termExec";
import { DriveError } from "../phone/driveApi";
import { ConvIcon } from "./ConvIcon";
import { copyTextOk, keepFocus } from "./ConvText";
import "./convExec.css";

// ----- the words -----

export const EXEC_TITLE = "Run this command on the terminal's machine, outside the agent";
export const EXEC_CONFIRM_TITLE = "Click again to run this on the terminal's machine";
export const EXEC_RUNNING_TITLE = "A command from this block is running";
export const EXEC_RUNNING_TEXT = "Running on the terminal's machine.";
export const EXEC_TOO_LONG_TITLE = "Command too long";
export const EXEC_TRUNCATED_TEXT = "The output was cut at the server's limit.";
export const EXEC_NO_OUTPUT_TEXT = "No output.";
export const EXEC_BUSY_TEXT = "Two commands are already running. Try again.";
export const EXEC_RUNNER_OLD_TEXT = "The terminal runner on the machine needs an update.";
export const EXEC_DISABLED_TEXT = "Run here is turned off on this daemon.";
export const EXEC_FAILED_TEXT = "Could not run the command";
export const EXEC_COPY_LABEL = "Copy output";
export const EXEC_DISMISS_LABEL = "Dismiss the result";
export const EXEC_OUTPUT_LABEL = "Command output";

/** The line under the command of an armed button: where a confirm runs it. */
export function execWhereText(shell: TermExecShell): string {
  return `Runs with ${shell} on the terminal's machine, in the terminal's folder. The agent does not see it.`;
}

/** The route's limit on the command, in UTF-8 bytes. */
export const EXEC_MAX_BYTES = 2000;
/** "Copied" stays this long. */
const COPIED_MS = 1500;

/** The request's shell for a fence language of a shell block: `sh` and `shell` are `sh`. */
export function execShell(lang: string): TermExecShell {
  const l = lang.toLowerCase();
  return l === "bash" || l === "zsh" ? l : "sh";
}

/** Over the route's byte limit. A UTF-16 unit is at most three bytes, so most commands are not encoded. */
export function execTooLong(command: string): boolean {
  return command.length * 3 > EXEC_MAX_BYTES && new TextEncoder().encode(command).length > EXEC_MAX_BYTES;
}

function execErrorText(e: unknown): string {
  if (e instanceof DriveError) return e.type === TERM_EXEC_DISABLED_TYPE ? EXEC_DISABLED_TEXT : `${EXEC_FAILED_TEXT}: ${e.detail}`;
  return e instanceof Error && e.message !== "" ? `${EXEC_FAILED_TEXT}: ${e.message}` : EXEC_FAILED_TEXT;
}

// ----- the host -----

/** What one block last ran. */
export type ConvExecEntry =
  | { k: "pending"; startedAt: number }
  | { k: "done"; shell: TermExecShell; reply: TermExecReply }
  | { k: "failed"; message: string };

export interface ConvExecValue {
  /** By block key. */
  entries: ReadonlyMap<string, ConvExecEntry>;
  /** Sends the one request; the entry is `pending` until it answers. */
  start(key: string, command: string, shell: TermExecShell): void;
  dismiss(key: string): void;
}

const NO_ENTRIES: ReadonlyMap<string, ConvExecEntry> = new Map();

/** The status lines of an entry, first line first. Nothing while it runs. */
export function execResultLines(entry: ConvExecEntry): string[] {
  if (entry.k === "pending") return [];
  if (entry.k === "failed") return [entry.message];
  const r = entry.reply;
  if (r.state === "shell-not-found") return [`${entry.shell} was not found on the terminal's machine.`];
  if (r.state === "busy") return [EXEC_BUSY_TEXT];
  if (r.state === "runner-too-old") return [EXEC_RUNNER_OLD_TEXT];
  const took = r.duration_ms < 1000 ? `${r.duration_ms} ms` : `${(r.duration_ms / 1000).toFixed(1)} s`;
  let first = `timed out after ${took}`;
  if (r.state === "exited") first = `exit ${r.exit_code ?? "?"} in ${took}`;
  else if (r.state === "signaled") first = `killed by signal ${r.signal ?? "?"} after ${took}`;
  const lines = [first];
  if (r.truncated) lines.push(EXEC_TRUNCATED_TEXT);
  if (r.output === "") lines.push(EXEC_NO_OUTPUT_TEXT);
  return lines;
}

/**
 * EXEC: the value a host carries for its view, or null when the daemon does not offer the
 * operation. One request per `start`; a failure is an entry, never a retry.
 */
export function useConvExecHost(termId: string, enabled: boolean): ConvExecValue | null {
  const [entries, setEntries] = useState(NO_ENTRIES);
  const put = useCallback((key: string, entry: ConvExecEntry | null): void => {
    setEntries((prev) => {
      const next = new Map(prev);
      if (entry) next.set(key, entry);
      else next.delete(key);
      return next;
    });
  }, []);
  const start = useCallback(
    (key: string, command: string, shell: TermExecShell): void => {
      put(key, { k: "pending", startedAt: Date.now() });
      void termExec(termId, { command, shell })
        .then(
          (reply): ConvExecEntry => ({ k: "done", shell, reply }),
          (e: unknown): ConvExecEntry => ({ k: "failed", message: execErrorText(e) }),
        )
        .then((entry) => put(key, entry));
    },
    [termId, put],
  );
  const dismiss = useCallback((key: string): void => put(key, null), [put]);
  return useMemo(() => (enabled ? { entries, start, dismiss } : null), [enabled, entries, start, dismiss]);
}

// ----- the two-step arm, shared with Run -----

const takeKey = (e: KeyboardEvent): void => {
  e.preventDefault();
  e.stopPropagation();
};

/** Takes an Escape press: this keydown and its repeats while the key stays down, nothing after them. */
function takeEscape(first: KeyboardEvent): void {
  takeKey(first);
  const rest = (e: KeyboardEvent): void => {
    if (e.type === "keydown" && e.key === "Escape" && e.repeat) {
      takeKey(e);
      return;
    }
    document.removeEventListener("keydown", rest, true);
    document.removeEventListener("keyup", rest, true);
  };
  document.addEventListener("keydown", rest, true);
  document.addEventListener("keyup", rest, true);
}

/**
 * While `armed`, Escape and any other use of the page call `disarm`. The Escape that disarms does
 * only that, wherever the keyboard is: it is neither the view's close nor, typed in the terminal,
 * the agent's interrupt. The document's capture phase comes before every listener inside the page,
 * the terminal's own capture listener included. An Escape of an input method is left to it.
 */
export function useDisarmElsewhere(armed: boolean, btn: RefObject<HTMLButtonElement | null>, disarm: () => void): void {
  useEffect(() => {
    if (!armed) return;
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === "Escape") {
        if (!e.isComposing && e.keyCode !== 229) takeEscape(e);
        disarm();
      } else if (e.target !== btn.current) disarm();
    };
    const onPointer = (e: Event): void => {
      if (e.target instanceof Node && btn.current?.contains(e.target)) return;
      disarm();
    };
    document.addEventListener("keydown", onKey, true);
    document.addEventListener("pointerdown", onPointer, true);
    return () => {
      document.removeEventListener("keydown", onKey, true);
      document.removeEventListener("pointerdown", onPointer, true);
    };
  }, [armed, btn, disarm]);
}

/** What a block tells the list it stands in. The value is stable for the list's life. */
export interface ConvBlockHost {
  /** What the block shows of a command changed, and with it the block's height. */
  resized(): void;
  /** A button of the block is armed (true), or no longer: until then the list does not follow new turns. */
  hold(on: boolean): void;
}

/** Null outside a list. */
export const ConvBlockHostContext = createContext<ConvBlockHost | null>(null);

/** Tells the list about one two-step button. `shown` is a new value whenever its note or result is another one. */
export function useTellList(armed: boolean, shown: unknown): void {
  const list = useContext(ConvBlockHostContext);
  const last = useRef(shown);
  useLayoutEffect(() => {
    if (last.current === shown) return;
    last.current = shown;
    list?.resized();
  }, [list, shown]);
  useLayoutEffect(() => {
    if (!armed || !list) return;
    list.hold(true);
    return () => list.hold(false);
  }, [list, armed]);
}

/**
 * A confirm that comes sooner than this after the arm is ignored and the button stays armed: a
 * double tap, a key bounce or a repeating key is the gesture that armed, not a second decision.
 */
export const CONFIRM_DWELL_MS = 500;

/**
 * What keeps ONE gesture from both arming and confirming a two-step button. Its only clock is the
 * timer queue.
 */
export interface ConfirmGuard {
  /** Goes on the button: a held Enter or Space does not activate it. */
  keys: { onKeyDown(e: ReactKeyboardEvent<HTMLButtonElement>): void; onKeyUp(e: ReactKeyboardEvent<HTMLButtonElement>): void };
  /** A key is being held on the button: a click now is its repeat and neither arms nor confirms. */
  held(): boolean;
  /** The button armed: the dwell starts over. */
  armed(): void;
  /** The dwell since the arm has passed: a click may confirm. */
  ripe(): boolean;
  /** The button lost the focus, so the key's release will not be seen here. */
  release(): void;
  dispose(): void;
}

function makeConfirmGuard(): ConfirmGuard {
  let held = false;
  let ripe = false;
  let timer = 0;
  return {
    keys: {
      onKeyDown: (e) => {
        if (e.key !== "Enter" && e.key !== " ") return;
        // Browsers click a focused button on every repeat of Enter; the repeat is prevented here,
        // and a click that still follows it is dropped by `held`.
        held = e.repeat;
        if (e.repeat) e.preventDefault();
      },
      onKeyUp: (e) => {
        if (e.key === "Enter" || e.key === " ") held = false;
      },
    },
    held: () => held,
    armed: () => {
      ripe = false;
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        ripe = true;
      }, CONFIRM_DWELL_MS);
    },
    ripe: () => ripe,
    release: () => {
      held = false;
    },
    dispose: () => window.clearTimeout(timer),
  };
}

/** The guard of one two-step button, the same object for the button's life. */
export function useConfirmGuard(): ConfirmGuard {
  const [guard] = useState(makeConfirmGuard);
  useEffect(() => guard.dispose, [guard]);
  return guard;
}

// ----- the control -----

export interface ConvExecControl {
  /** Goes in the code panel head, after Run and before Copy. */
  button: ReactElement;
  /** Goes under the head: the command and where it runs while armed, then the running line. */
  note: ReactElement;
  /** Goes under the code: the outcome and the output, until dismissed. */
  result: ReactElement;
  /** The block's command is running: Run is switched off too. */
  pending: boolean;
  disarm(): void;
}

export interface ConvExecControlArgs {
  /** Null = not offered; the hook then returns null. */
  exec: ConvExecValue | null;
  /** The block's key in the host's entries. */
  blockKey: string;
  /** The one command line, or "" when the block has none. */
  command: string;
  shell: TermExecShell;
  /** Why the block's command cannot be run, as the button's title. */
  refusal: string | null;
  /** An armed button disarms by itself after this long. */
  armMs: number;
  phone: boolean;
  /** Called when this button arms: the block's other action disarms. */
  onArm(): void;
}

/** EXEC: the Run here control of one code block, or null when the host does not offer it. */
export function useConvExecControl(a: ConvExecControlArgs): ConvExecControl | null {
  const { exec, blockKey, command, shell, armMs, phone, onArm } = a;
  const refusal = a.refusal ?? (execTooLong(command) ? EXEC_TOO_LONG_TITLE : null);
  const entry = exec?.entries.get(blockKey);
  const startedAt = entry?.k === "pending" ? entry.startedAt : null;
  const pending = startedAt !== null;
  const [armed, setArmed] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const [copied, setCopied] = useState(false);
  const armTimer = useRef(0);
  const copyTimer = useRef(0);
  const btn = useRef<HTMLButtonElement | null>(null);
  const guard = useConfirmGuard();
  useEffect(
    () => () => {
      window.clearTimeout(armTimer.current);
      window.clearTimeout(copyTimer.current);
    },
    [],
  );

  const disarm = useCallback((): void => {
    window.clearTimeout(armTimer.current);
    setArmed(false);
  }, []);

  // The command changed or stopped being runnable under an armed button: what was confirmed is gone.
  useEffect(() => {
    disarm();
  }, [refusal, command, shell, disarm]);

  useDisarmElsewhere(armed, btn, disarm);
  useTellList(armed, armed ? "armed" : entry);

  // The seconds shown while it runs, read from the clock so a throttled timer only delays the number.
  useEffect(() => {
    if (startedAt === null) return;
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [startedAt]);

  if (!exec) return null;

  const onClick = (e: MouseEvent<HTMLButtonElement>): void => {
    if (refusal !== null || pending || command === "" || guard.held()) return;
    if (!armed) {
      onArm();
      window.clearTimeout(armTimer.current);
      setArmed(true);
      guard.armed();
      armTimer.current = window.setTimeout(disarm, armMs);
      return;
    }
    // The second click of a double click, or one inside the dwell, is the same stray gesture that
    // armed it: the button stays armed.
    if (e.detail > 1 || !guard.ripe()) return;
    disarm();
    exec.start(blockKey, command, shell);
  };
  const onBlur = (): void => {
    guard.release();
    disarm();
  };

  const output = entry?.k === "done" ? entry.reply.output : "";
  const onCopy = (): void => {
    void copyTextOk(output).then((ok) => {
      if (!ok) return;
      setCopied(true);
      window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopied(false), COPIED_MS);
    });
  };
  const onDismiss = (e: MouseEvent<HTMLButtonElement>): void => {
    // A keyboard user stands on the button that is about to go: Run here takes the focus.
    if (document.activeElement === e.currentTarget) btn.current?.focus();
    window.clearTimeout(copyTimer.current);
    setCopied(false);
    exec.dismiss(blockKey);
  };

  const off = refusal !== null || pending;
  let title = EXEC_TITLE;
  if (refusal !== null) title = refusal;
  else if (pending) title = EXEC_RUNNING_TITLE;
  else if (armed) title = EXEC_CONFIRM_TITLE;
  let label = "Run here";
  let name = "Run here";
  if (pending) {
    label = "Running";
    name = "Running here";
  } else if (armed) {
    label = "Confirm";
    name = "Confirm: run here";
  }
  const Glyph = armed ? Icon.Check : Icon.Play;
  const px = phone ? 20 : 14;
  const secs = startedAt === null ? 0 : Math.max(0, Math.floor((now - startedAt) / 1000));
  const lines = entry ? execResultLines(entry) : [];
  const shown = entry !== undefined && !pending;
  let state = "none";
  if (entry?.k === "done") state = entry.reply.state;
  else if (entry?.k === "failed") state = "failed";

  return {
    pending,
    disarm,
    button: (
      <button
        ref={btn}
        type="button"
        className="kb-cvmd__run kb-cvmd__exec"
        data-testid="convmd-exec"
        aria-label={name}
        title={title}
        {...(armed ? { "data-armed": "" } : {})}
        {...(off ? { "aria-disabled": true } : {})}
        onMouseDown={keepFocus}
        onClick={onClick}
        onBlur={onBlur}
        {...guard.keys}
      >
        <Glyph className="kb-cvmd__runicon" width={px} height={px} aria-hidden="true" focusable={false} />
        <span className="kb-cvmd__runlabel">{label}</span>
      </button>
    ),
    note: (
      <div
        className="kb-cvmd__runstatus kb-cvmd__execnote"
        data-testid="convmd-exec-note"
        data-phase={armed ? "armed" : pending ? "running" : "idle"}
        role="status"
        aria-live="polite"
      >
        {armed ? (
          <>
            <span className="kb-cvmd__execcmd">{command}</span>
            <span className="kb-cvmd__execwhere">{execWhereText(shell)}</span>
          </>
        ) : pending ? (
          <>
            {EXEC_RUNNING_TEXT}
            {/* The count is for the eye: read out, it would speak every second. */}
            <span className="kb-cvmd__execsecs" data-testid="convmd-exec-secs" aria-hidden="true">{` ${secs} s`}</span>
          </>
        ) : null}
      </div>
    ),
    result: (
      <div className="kb-cvmd__execresult" data-testid="convmd-exec-result" data-state={state}>
        <div className="kb-cvmd__exechead">
          {/* Only the outcome is announced; the output is reached as its own region. */}
          <div className="kb-cvmd__execstatus" data-testid="convmd-exec-status" role="status" aria-live="polite">
            {lines.map((line) => (
              <div key={line} className="kb-cvmd__execline">
                {line}
              </div>
            ))}
          </div>
          {shown ? (
            <span className="kb-cvmd__execacts">
              {output !== "" ? (
                <>
                  <span className="kb-cvmd__copied" role="status" aria-live="polite" data-testid="convmd-exec-copied">
                    {copied ? "Copied" : ""}
                  </span>
                  <button
                    type="button"
                    className="kb-cvmd__copy"
                    data-testid="convmd-exec-copy"
                    aria-label={EXEC_COPY_LABEL}
                    title={EXEC_COPY_LABEL}
                    onMouseDown={keepFocus}
                    onClick={onCopy}
                  >
                    <ConvIcon name={copied ? "codecopied" : "codecopy"} phone={phone} />
                  </button>
                </>
              ) : null}
              <button
                type="button"
                className="kb-cvmd__copy"
                data-testid="convmd-exec-dismiss"
                aria-label={EXEC_DISMISS_LABEL}
                title={EXEC_DISMISS_LABEL}
                onMouseDown={keepFocus}
                onClick={onDismiss}
              >
                <Icon.X width={px} height={px} aria-hidden="true" focusable={false} />
              </button>
            </span>
          ) : null}
        </div>
        {output !== "" ? (
          <pre className="kb-cvmd__execout" data-testid="convmd-exec-output" role="region" aria-label={EXEC_OUTPUT_LABEL} tabIndex={0}>
            {output}
          </pre>
        ) : null}
      </div>
    ),
  };
}
