// RUN - run a shell command an answer shows.
//
// A `sh` / `shell` / `bash` / `zsh` fence of an answer offers Run: the command is typed into THIS
// terminal's agent as a shell escape (`!` + the command) and Enter is pressed, in one request of the
// existing drive route (`sendText(..., { enter: true })`). There is no route of its own and nothing
// else here writes to the terminal.
//
// The text is model-written, so nothing runs on one click: the first click arms the button and shows
// exactly what will be typed, a second click sends. A double click only arms. Only one command line
// is ever offered (`runnableCommand`), and only while the agent waits for input.
//
// The hosts (useConvViewPanel, usePhoneConvView) provide `ConvRunContext` around the view when the
// harness has `bangShell`; without a context the code panel is exactly what it was.

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
  type ReactElement,
} from "react";
import { Icon } from "@kb/ui/icons";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { harnessCaps } from "../harnessCaps";
import { DriveError, sendText, type Drive } from "../phone/driveApi";
import { ConvPhoneContext } from "./ConvIcon";
import { keepFocus } from "./ConvText";
import { ConvProvisionalContext } from "./tailContext";

// ----- the command -----

/** RUN: the longest command line that is offered. */
export const RUN_MAX_CHARS = 2000;

export type RunRefusal = "empty" | "multiline" | "too-long" | "control";
export type Runnable = { ok: true; command: string } | { ok: false; reason: RunRefusal };

const PROMPT_MARK = /^\s*[$%] /;

/** A line the shell continues on the next one: it ends with an odd number of backslashes. */
function continues(line: string): boolean {
  let n = 0;
  for (let i = line.length - 1; i >= 0 && line[i] === "\\"; i -= 1) n += 1;
  return n % 2 === 1;
}

/**
 * A control character other than tab, or a mark that changes how the line reads without showing
 * (direction marks and overrides, line and paragraph separators): the confirm line must show what
 * is typed.
 */
function hasControl(s: string): boolean {
  for (let i = 0; i < s.length; i += 1) {
    const c = s.charCodeAt(i);
    if (c === 9) continue;
    if (c < 32 || (c >= 127 && c < 160)) return true;
    if (c === 0x200e || c === 0x200f || (c >= 0x2028 && c <= 0x202e) || (c >= 0x2066 && c <= 0x2069)) return true;
  }
  return false;
}

/**
 * The ONE command line a code block holds, or why there is none. Blank lines and comment lines are
 * dropped, one leading prompt marker (`$ ` or `% `) is removed per line, and a line that ends with a
 * backslash is joined to the next (the backslash and the line break removed, as the shell does).
 */
export function runnableCommand(code: string): Runnable {
  const lines: string[] = [];
  for (const raw of code.split(/\r?\n/)) {
    const lead = raw.trimStart();
    if (lead === "" || lead.startsWith("#")) continue;
    const line = raw.replace(PROMPT_MARK, "");
    if (line.trim() !== "") lines.push(line);
  }
  const joined: string[] = [];
  let open = false;
  for (const line of lines) {
    const more = continues(line);
    const piece = more ? line.slice(0, -1) : line;
    if (open) joined[joined.length - 1] += piece;
    else joined.push(piece);
    open = more;
  }
  if (joined.length > 1) return { ok: false, reason: "multiline" };
  const command = (joined[0] ?? "").trim();
  if (command === "") return { ok: false, reason: "empty" };
  if (command.length > RUN_MAX_CHARS) return { ok: false, reason: "too-long" };
  if (hasControl(command)) return { ok: false, reason: "control" };
  return { ok: true, command };
}

const RUN_LANGS: ReadonlySet<string> = new Set(["sh", "shell", "bash", "zsh"]);

/** RUN: the fence languages that are a shell command (any case). */
export function isRunLang(lang: string): boolean {
  return RUN_LANGS.has(lang.toLowerCase());
}

// ----- the context -----

export type ConvRunState = "ready" | "busy" | "blocked" | "unknown";
export type ConvRunResult = { ok: true } | { ok: false; message: string };

export interface ConvRunValue {
  state: ConvRunState;
  /** Types `!` + `command` into the terminal's agent and presses Enter. */
  run(command: string): Promise<ConvRunResult>;
}

/** RUN: null (the default) = Run is not offered at all. */
export const ConvRunContext = createContext<ConvRunValue | null>(null);

export const RUN_REFUSAL_TITLE: Record<RunRefusal, string> = {
  empty: "Nothing to run",
  multiline: "Run takes one command line",
  "too-long": "Command too long",
  control: "Command has a control character",
};

export const RUN_STATE_TITLE: Record<Exclude<ConvRunState, "ready">, string> = {
  busy: "The agent is working",
  blocked: "The agent is waiting for an answer",
  unknown: "Run needs a terminal bound to this session",
};

export const RUN_TITLE = "Run this command in the terminal";
export const RUN_CONFIRM_TITLE = "Click again to type this into the terminal";
export const RUN_SENDING_TITLE = "Sending";
export const RUN_SENT_TEXT = "Sent to the terminal";
export const RUN_FAILED_TEXT = "Could not send the command";
/** An armed button disarms by itself after this long. */
export const RUN_ARM_MS = 6_000;
/** "Sent to the terminal" stays this long. */
export const RUN_SENT_MS = 3_000;
/** A failure message stays this long. */
export const RUN_FAILED_MS = 8_000;

/**
 * RUN: what the live row of the terminal's bound session says. `verified` is false for a guessed
 * binding (`session_hint`) or none. Ready only while the agent waits for input: an ended session is
 * unknown, because its pane may hold a plain shell, where `!` means something else.
 */
export function convRunState(row: Pick<LiveStatusRow, "state" | "blocked"> | undefined, verified: boolean): ConvRunState {
  if (!verified || !row) return "unknown";
  if (row.blocked) return "blocked";
  if (row.state === "working" || row.state === "stalled") return "busy";
  if (row.state === "waiting" || row.state === "cold") return "ready";
  return "unknown";
}

// `!command` is never the one text the background guard asks about, so no confirm host is needed.
const declineAll = async (): Promise<boolean> => false;

/**
 * RUN: the context value a host provides around its view, or null when the harness does not run a
 * `!` line as a shell command. The gate is read again at send time.
 */
export function useConvRunHost(a: { termId: string; harness: string; state: ConvRunState }): ConvRunValue | null {
  const { termId, harness, state } = a;
  const offered = harnessCaps(harness).bangShell;
  const stateRef = useRef(state);
  stateRef.current = state;
  const run = useCallback(
    async (command: string): Promise<ConvRunResult> => {
      const now = stateRef.current;
      if (now !== "ready") return { ok: false, message: RUN_STATE_TITLE[now] };
      const drive: Drive = { termId, harness, viewer: null, confirm: declineAll };
      try {
        const r = await sendText(drive, `!${command}`, { enter: true });
        if (r.kind === "sent") return { ok: true };
        if (r.kind === "declined") return { ok: false, message: RUN_FAILED_TEXT };
        return { ok: false, message: `Typed, but Enter was not sent: ${r.detail}` };
      } catch (e) {
        return { ok: false, message: e instanceof DriveError ? e.detail : e instanceof Error ? e.message : RUN_FAILED_TEXT };
      }
    },
    [termId, harness],
  );
  return useMemo(() => (offered ? { state, run } : null), [offered, state, run]);
}

// ----- the button -----

type Phase = { k: "idle" } | { k: "armed" } | { k: "sending" } | { k: "sent" } | { k: "failed"; message: string };

const IDLE: Phase = { k: "idle" };
const ARMED: Phase = { k: "armed" };
const SENDING: Phase = { k: "sending" };
const SENT: Phase = { k: "sent" };

export interface ConvRunControl {
  /** Goes in the code panel head, before Copy. */
  button: ReactElement;
  /** Goes under the head: what will be typed, then the outcome. Empty while there is nothing to say. */
  status: ReactElement;
}

/**
 * RUN: the Run control of one code block, or null when it is not offered (no context, another
 * language, or the block is in the turn that is still being written). `turnId` is the turn the
 * block belongs to.
 */
export function useConvRunControl(code: string, lang: string, turnId: string | null): ConvRunControl | null {
  const ctx = useContext(ConvRunContext);
  const provisional = useContext(ConvProvisionalContext);
  const phone = useContext(ConvPhoneContext);
  const offered = ctx !== null && isRunLang(lang) && !(provisional !== null && provisional === turnId);
  const parsed = useMemo(() => (offered ? runnableCommand(code) : null), [offered, code]);
  const [phase, setPhase] = useState<Phase>(IDLE);
  const timer = useRef(0);
  const btn = useRef<HTMLButtonElement | null>(null);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      window.clearTimeout(timer.current);
    };
  }, []);

  const state = ctx?.state ?? "unknown";
  const command = parsed?.ok ? parsed.command : "";
  let reason: string | null = null;
  if (parsed && !parsed.ok) reason = RUN_REFUSAL_TITLE[parsed.reason];
  else if (state !== "ready") reason = RUN_STATE_TITLE[state];
  const armed = phase.k === "armed";

  // Only an armed button changes; a left-over arm timer that fires later is then a no-op.
  const disarm = useCallback((): void => setPhase((p) => (p.k === "armed" ? IDLE : p)), []);

  // The gate closed or the command changed under an armed button: what was confirmed is gone.
  useEffect(() => {
    disarm();
  }, [reason, command, disarm]);

  // While armed, Escape and any other use of the page disarm. Escape on the button itself stops
  // here, so it is not also read as the view's close.
  useEffect(() => {
    if (!armed) return;
    const onKey = (e: KeyboardEvent): void => {
      const own = e.target === btn.current;
      if (e.key === "Escape") {
        if (own) e.stopPropagation();
        disarm();
      } else if (!own) disarm();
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
  }, [armed, disarm]);

  if (!offered || !ctx) return null;

  const onClick = (e: MouseEvent<HTMLButtonElement>): void => {
    if (reason !== null || phase.k === "sending" || command === "") return;
    if (phase.k !== "armed") {
      window.clearTimeout(timer.current);
      setPhase(ARMED);
      timer.current = window.setTimeout(disarm, RUN_ARM_MS);
      return;
    }
    // The second click of a double click is the same stray gesture that armed it.
    if (e.detail > 1) return;
    window.clearTimeout(timer.current);
    setPhase(SENDING);
    void ctx
      .run(command)
      .catch((err: unknown): ConvRunResult => ({ ok: false, message: err instanceof Error ? err.message : RUN_FAILED_TEXT }))
      .then((r) => {
        if (!mounted.current) return;
        setPhase(r.ok ? SENT : { k: "failed", message: r.message });
        timer.current = window.setTimeout(() => setPhase(IDLE), r.ok ? RUN_SENT_MS : RUN_FAILED_MS);
      });
  };

  const off = reason !== null || phase.k === "sending";
  const title = reason ?? (phase.k === "sending" ? RUN_SENDING_TITLE : armed ? RUN_CONFIRM_TITLE : RUN_TITLE);
  const Glyph = armed ? Icon.Check : Icon.Terminal;
  const px = phone ? 20 : 14;
  let note = "";
  if (armed || phase.k === "sending") note = `!${command}`;
  else if (phase.k === "sent") note = RUN_SENT_TEXT;
  else if (phase.k === "failed") note = phase.message;

  return {
    button: (
      <button
        ref={btn}
        type="button"
        className="kb-cvmd__run"
        data-testid="convmd-run"
        title={title}
        {...(armed ? { "data-armed": "" } : {})}
        {...(off ? { "aria-disabled": true } : {})}
        onMouseDown={keepFocus}
        onClick={onClick}
        onBlur={disarm}
      >
        <Glyph className="kb-cvmd__runicon" width={px} height={px} aria-hidden="true" focusable={false} />
        <span className="kb-cvmd__runlabel">{armed ? "Confirm" : "Run"}</span>
      </button>
    ),
    status: (
      <div className="kb-cvmd__runstatus" data-testid="convmd-run-status" data-phase={phase.k} role="status" aria-live="polite">
        {note}
      </div>
    ),
  };
}
