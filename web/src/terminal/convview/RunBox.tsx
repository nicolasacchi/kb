// RUNS - Run for the commands of an answer, where the daemon has `[terminal] exec` on. One component
// for the Conversation view over a terminal, the phone's and the conversation panel.
//
// Under the block stands one button. The first press shows exactly what will run, with a tick for
// each command when there are several; Run now is the second press and has to be a gesture of its own
// (`confirmGuard.ts`). Then a small real terminal stands under the commands (RunScreen.tsx) until the
// person closes it: also after a reload and on another device, because the run is on the machine and
// the list of runs says which block it belongs to. "Go on" shows the commands that are left and needs
// the second press again. The agent has no part in any of it: the person may put the result into the
// message, and sends that himself.

import {
  lazy,
  Suspense,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
  type MouseEvent,
  type ReactElement,
  type ReactNode,
} from "react";
import type { TermRun } from "../../api/generated/TermRun";
import { readTermRun } from "../../api/termRuns";
import { pasteLineLimit } from "../harnessCaps";
import { DriveError } from "../phone/driveError";
import { quoteOnPrompt } from "../quote/quote";
import { quotePlace } from "../quote/quotePlace";
import { terminalKind } from "../termStyles";
import { useTerms } from "../useTerms";
import { useConfirmGuard, useTellList, type ConfirmGuard } from "./confirmGuard";
import { ConvPhoneContext } from "./ConvIcon";
import { ConvRunContext } from "./ConvRun";
import { keepFocus } from "./ConvText";
import { blockKey, looksLikeCommands, markText, namesToAsk, PLAN_REFUSED_TEXT, runPlan, type RunPlan } from "./runBlock";
import { guessGrid } from "./runGrid";
import type { RunScreenHandle } from "./RunScreen";
import { useRunsFacts, type RunsFacts, type RunsHost } from "./runsStore";
import { failedStep, isOver, resultText, runStatus, stepMark } from "./runWords";
import { ConvGrowingContext, ConvProvisionalContext } from "./tailContext";
import "./convRunBox.css";

const RunScreen = lazy(() => import("./RunScreen"));

/** The rows of the daemon's result text, and what stands above it in the message. */
const RESULT_LINES = 200;
const RESULT_HEAD = 4;
const COULD_NOT = "That did not work";

const say = (e: unknown): string => (e instanceof DriveError ? e.detail : e instanceof Error && e.message !== "" ? e.message : COULD_NOT);

export interface RunOffer {
  host: RunsHost;
  facts: RunsFacts;
  plan: RunPlan;
  block: string;
  /** The newest run of this block. */
  run: TermRun | null;
  /** The block has no language: a quieter button. */
  quiet: boolean;
}

/** RUNS: what stands under this block, or null. `line`: where the block stands in its text. */
export function useRunOffer(code: string, lang: string, turnId: string | null, line: number): RunOffer | null {
  const host = useContext(ConvRunContext)?.runs ?? null;
  const provisional = useContext(ConvProvisionalContext);
  const growing = useContext(ConvGrowingContext);
  const may = host !== null && turnId !== null && !growing && turnId !== provisional;
  const plan = useMemo(() => (may ? runPlan(code, lang) : null), [may, code, lang]);
  const facts = useRunsFacts(plan === null ? null : (host?.store ?? null));
  const block = useMemo(() => blockKey(turnId ?? "", code, line), [turnId, code, line]);
  const quiet = lang === "";
  const store = host?.store;
  const heads = quiet ? (plan?.heads ?? null) : null;
  const asks = facts.state === "ready" && facts.tooOld === null;
  useEffect(() => {
    if (heads !== null && asks) store?.ask(namesToAsk(heads));
  }, [heads, asks, store]);
  if (host === null || plan === null || facts.state === "off") return null;
  const mine = facts.runs.filter((r) => r.block === block);
  const run = mine.length === 0 ? null : mine.reduce((a, b) => (b.started_at >= a.started_at ? b : a));
  if (run === null && quiet && (heads === null || facts.tooOld !== null || looksLikeCommands(heads, facts.programs) !== true)) return null;
  return { host, facts, plan, block, run, quiet };
}

/** The Copy button goes with a command that hides something. */
export const hidesSomething = (offer: RunOffer | null): boolean => offer?.plan.refused === "hidden";

type Ask = { k: "start"; picks: boolean[] } | { k: "go"; from: number };
type Busy = "start" | "stop" | "close" | "text";

function Command({ text }: { text: string }): ReactElement {
  return (
    <code className="kb-run__cmd">
      {markText(text).map((m, i) =>
        m.code === undefined ? (
          m.text
        ) : (
          <span key={i}>
            {m.text}
            <span className="kb-run__code" data-testid="run-code" {...(m.hidden ? { "data-hidden": "" } : {})}>
              {m.code}
            </span>
          </span>
        ),
      )}
    </code>
  );
}

/** Where it will run: the folder the terminal was started in. */
function Where({ termId }: { termId: string }): ReactElement {
  const { terms } = useTerms();
  const cwd = terms.find((t) => t.id === termId)?.cwd ?? "";
  return cwd === "" ? <>in the folder of this terminal</> : <>in the folder <b data-testid="run-cwd">{cwd}</b></>;
}

export function RunBox({ offer, children }: { offer: RunOffer; children: ReactNode }): ReactElement {
  const { host, facts, plan, block, run, quiet } = offer;
  const { store, harness } = host;
  const { termId } = store;
  const phone = useContext(ConvPhoneContext);
  const [ask, setAsk] = useState<Ask | null>(null);
  const [busy, setBusy] = useState<Busy | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [given, setGiven] = useState(false);
  const box = useRef<HTMLDivElement | null>(null);
  const screen = useRef<RunScreenHandle | null>(null);
  const guard = useConfirmGuard();
  const over = run !== null && isOver(run);
  const password = run !== null && !over && run.password;
  const marks = useMemo(() => plan.steps.map(markText), [plan]);
  const lookalike = plan.refused === null && marks.some((m) => m.some((x) => x.code !== undefined));

  /** Put the keyboard on a part of the box after the next paint of it. Not on the phone: its keyboard would go. */
  const wanted = useRef<string | null>(null);
  const then = (part: string): void => {
    if (!phone) wanted.current = part;
  };
  useLayoutEffect(() => {
    if (wanted.current === null) return;
    // It was over before its Stop could be shown.
    if (wanted.current === "stop" && over) wanted.current = "close";
    const el = box.current?.querySelector<HTMLElement>(`[data-part="${wanted.current}"]`);
    if (!el) return;
    wanted.current = null;
    el.focus({ preventScroll: true });
    el.scrollIntoView?.({ block: "nearest" });
  });

  // The commands changed under an open question, or the run it was about went on without us.
  useEffect(() => setAsk(null), [plan, run?.run, run?.state]);
  useEffect(() => {
    setGiven(false);
    setError(null);
  }, [run?.run, run?.state]);

  const steps = run?.steps.map((s) => `${s.state}`).join() ?? "";
  useTellList(ask !== null || password, `${ask?.k} ${busy} ${error} ${given} ${run?.run} ${run?.state} ${password} ${steps}`);

  const act = async (what: Busy, doIt: () => Promise<void>): Promise<void> => {
    if (busy !== null) return;
    setBusy(what);
    setError(null);
    try {
      await doIt();
    } catch (e) {
      setError(say(e));
      void store.refresh();
    } finally {
      setBusy(null);
    }
  };

  const question = (next: Ask): void => {
    if (guard.held()) return;
    guard.armed();
    setError(null);
    setAsk(next);
    then("now");
  };
  const askStart = (): void => {
    // Started again: the ticks of the last time.
    const before = run === null ? null : new Set(run.steps.map((s) => s.text));
    const picks = plan.steps.map((s) => before === null || before.has(s));
    question({ k: "start", picks: picks.includes(true) ? picks : picks.map(() => true) });
  };
  const cancel = (): void => {
    setAsk(null);
    setError(null);
    then(run === null ? "run" : "again");
  };

  const chosen = ask?.k === "start" ? plan.steps.map((text, i) => ({ text, n: i + 1 })).filter((_, i) => ask.picks[i]) : [];
  const left = ask?.k === "go" && run !== null ? run.steps.slice(ask.from - 1).map((s) => s.text) : [];
  const count = ask?.k === "go" ? left.length : chosen.length;

  const runNow = (e: MouseEvent<HTMLButtonElement>): void => {
    if (ask === null || count === 0 || guard.held() || e.detail > 1 || !guard.ripe()) return;
    void act("start", async () => {
      if (ask.k === "go") {
        if (run !== null) await store.go(run.run, { from: ask.from, steps: left });
      } else {
        const style = box.current === null ? null : getComputedStyle(box.current);
        const font = (style === null ? 0 : parseFloat(style.fontSize)) || 13;
        // The height is the one of `.kb-run__screen`.
        const size = guessGrid((box.current?.clientWidth ?? 0) - font * 2, font * 18, font);
        try {
          await store.start({ block, shell: plan.shell, script: plan.script, steps: chosen.map((c) => c.text), ...size, look: terminalKind(termId) });
        } catch (err) {
          // The daemon counts the commands it got; the person sees them all.
          if (err instanceof DriveError) {
            const detail = err.detail.replace(/^Command (\d+)/, (all, n: string) => (chosen[Number(n) - 1] ? `Command ${chosen[Number(n) - 1].n}` : all));
            throw new DriveError(err.status, err.type, detail);
          }
          throw err;
        }
      }
      setAsk(null);
      then("stop");
    });
  };
  const stop = (): void => {
    if (run !== null) void act("stop", () => store.stop(run.run));
  };
  const close = (): void => {
    if (run === null) return;
    void act("close", async () => {
      if (await store.close(run.run)) then("run");
      else setError("It would not end. It stays here.");
    });
  };
  const give = (): void => {
    if (run === null) return;
    void act("text", async () => {
      const out = await readTermRun(termId, run.run);
      // On the prompt a long text goes in several pastes. A message field is sent in one.
      const inField = (quotePlace(termId, "field")?.() ?? null) !== null;
      const room = inField ? Math.min(RESULT_LINES, pasteLineLimit(harness) - RESULT_HEAD) : RESULT_LINES;
      if (quoteOnPrompt(termId, harness, resultText(run, out, room))) setGiven(true);
    });
  };
  const onExit = useCallback((): void => void store.refresh(), [store]);
  const onLeave = useCallback((): void => {
    box.current?.querySelector<HTMLElement>('[data-part="stop"], [data-part="again"], [data-part="close"]')?.focus();
  }, []);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.key !== "Escape" || ask === null || e.nativeEvent.isComposing) return;
    e.preventDefault();
    e.stopPropagation();
    cancel();
  };

  if (run === null && facts.tooOld !== null) {
    return (
      <>
        {children}
        <div className="kb-run__part" data-runbox="">
          <p className="kb-run__note" data-testid="run-too-old">
            {facts.tooOld}
          </p>
        </div>
      </>
    );
  }

  const status = run === null ? null : runStatus(run);
  const several = (ask?.k === "start" ? plan.steps.length : (run?.steps.length ?? plan.steps.length)) > 1;
  const showsList = ask !== null || run !== null || plan.refused === "hidden" || lookalike;
  const goOn = run !== null && run.state === "failed" ? run.go_on : null;

  let list: ReactElement[];
  if (ask?.k === "start" || run === null) {
    list = plan.steps.map((text, i) => (
      <li key={i} {...(ask?.k === "start" && !ask.picks[i] ? { "data-off": "" } : {})}>
        {ask?.k === "start" && several ? (
          <label className="kb-run__pick">
            <input
              type="checkbox"
              checked={ask.picks[i]}
              disabled={busy !== null}
              onChange={(e) => setAsk({ k: "start", picks: ask.picks.map((p, k) => (k === i ? e.target.checked : p)) })}
            />
            <span className="kb-run__mark">{i + 1}</span>
            <Command text={text} />
          </label>
        ) : (
          <>
            <span className="kb-run__mark" aria-hidden="true">
              {several ? i + 1 : "$"}
            </span>
            <Command text={text} />
          </>
        )}
      </li>
    ));
  } else {
    list = run.steps.map((s, i) => {
      const mark = ask?.k === "go" && i >= ask.from - 1 ? null : stepMark(run, i);
      return (
        <li key={i} {...(mark?.tone === "off" ? { "data-off": "" } : {})}>
          {mark === null ? (
            <span className="kb-run__mark">{several ? i + 1 : "$"}</span>
          ) : (
            <span className="kb-run__mark" data-tone={mark.tone} role="img" aria-label={mark.word}>
              {mark.sign}
            </span>
          )}
          <Command text={s.text} />
        </li>
      );
    });
  }

  return (
    <div
      className="kb-run"
      data-runbox=""
      data-testid="run-box"
      data-state={ask !== null ? "sure" : (run?.state ?? "idle")}
      ref={box}
      onKeyDown={onKeyDown}
    >
      {showsList ? (
        <ol className="kb-run__list" aria-label="Commands" data-testid="run-list">
          {list}
        </ol>
      ) : (
        children
      )}
      {lookalike ? (
        <p className="kb-run__note" data-tone="wait">
          A character here is not the one it looks like. Its code stands behind it.
        </p>
      ) : null}

      {ask === null && run === null ? (
        <div className="kb-run__part">
          {plan.refused !== null ? (
            <p className="kb-run__note" data-testid="run-refused">
              {PLAN_REFUSED_TEXT[plan.refused]}
            </p>
          ) : (
            <div className="kb-run__acts">
              <Button part="run" main={!quiet} quiet={quiet} guard={guard} onClick={askStart}>
                Run
              </Button>
            </div>
          )}
        </div>
      ) : null}

      {ask !== null ? (
        <div className="kb-run__part" role="group" aria-label="Confirm" data-testid="run-sure">
          <p className="kb-run__note">
            {ask.k === "go" ? (
              "It goes on in the same shell, with its folder and its variables."
            ) : (
              <>
                It runs as you, <Where termId={termId} />.
              </>
            )}
            {count > 1 ? " In order, and it stops at the first failure." : ""}
          </p>
          <div className="kb-run__acts">
            <Button part="now" main guard={guard} off={count === 0 || busy !== null} onClick={runNow}>
              {busy === "start" ? "Starting" : several ? `Run now (${count} ${count === 1 ? "command" : "commands"})` : "Run now"}
            </Button>
            <Button part="cancel" off={busy !== null} onClick={cancel}>
              Cancel
            </Button>
          </div>
        </div>
      ) : null}

      {run !== null && status !== null ? (
        <div className="kb-run__part" data-testid="run-panel" data-run={run.run}>
          <p className="kb-run__status" data-tone={status.tone} data-testid="run-status" role="status">
            {busy === "stop" ? "Stopping" : status.text}
          </p>
          {password ? (
            <p className="kb-run__note">
              {phone ? "Write it below." : "Write it in the terminal."} It is not shown while you type, and kb does not keep it.
            </p>
          ) : null}
          {run.state === "lost" ? null : (
            <Suspense fallback={<div className="kb-run__screen" />}>
              <RunScreen termId={termId} run={run.run} typing={!over} takes={password && !phone} alive={!over || goOn !== null} onExit={onExit} onLeave={onLeave} handle={screen} />
            </Suspense>
          )}
          {phone && !over ? <Typing password={password} send={(data) => screen.current?.send(data) ?? false} /> : null}
          {ask !== null ? null : over ? (
            <>
              <div className="kb-run__acts">
                {goOn !== null ? (
                  <Button part="again" main guard={guard} off={busy !== null} onClick={() => question({ k: "go", from: goOn })}>
                    {goOn === 1 ? "Try again" : `Go on from command ${goOn}`}
                  </Button>
                ) : run.state === "done" ? null : (
                  <Button part="again" main guard={guard} off={busy !== null || plan.refused !== null} onClick={askStart}>
                    Start again
                  </Button>
                )}
                {goOn !== null && goOn < run.steps.length && failedStep(run) === goOn ? (
                  <Button part="pass" guard={guard} off={busy !== null} onClick={() => question({ k: "go", from: goOn + 1 })}>
                    {`Leave it out, go on from command ${goOn + 1}`}
                  </Button>
                ) : null}
                {run.state === "lost" || given ? null : (
                  <Button part="give" off={busy !== null} onClick={give}>
                    Give the result to the agent
                  </Button>
                )}
                <Button part="close" off={busy !== null} onClick={close}>
                  {busy === "close" ? "Closing" : "Close"}
                </Button>
              </div>
              {run.state === "lost" ? null : (
                <p className="kb-run__note" data-testid="run-hint">
                  {given
                    ? "It stands in your message. Read it before you send it: kb does not know every secret. It stays written in the conversation."
                    : "The output stays until you close it. A restart of the machine ends it."}
                </p>
              )}
            </>
          ) : (
            <div className="kb-run__acts">
              {run.state === "running" ? (
                <Button part="stop" off={busy !== null} onClick={stop}>
                  {busy === "stop" ? "Stopping" : "Stop"}
                </Button>
              ) : (
                <Button part="close" off={busy !== null} onClick={close}>
                  Close
                </Button>
              )}
            </div>
          )}
        </div>
      ) : null}
      {error !== null ? (
        <p className="kb-run__note kb-run__part" data-tone="bad" data-testid="run-error" role="alert">
          {error}
        </p>
      ) : null}
    </div>
  );
}

interface ButtonProps {
  part: string;
  main?: boolean;
  quiet?: boolean;
  off?: boolean;
  /** A button that asks or confirms: a held key does not press it. */
  guard?: ConfirmGuard;
  onClick(e: MouseEvent<HTMLButtonElement>): void;
  children: ReactNode;
}

function Button({ part, main, quiet, off, guard, onClick, children }: ButtonProps): ReactElement {
  return (
    <button
      type="button"
      className="kb-run__btn"
      data-part={part}
      data-testid={`run-${part}`}
      {...(main ? { "data-main": "" } : {})}
      {...(quiet ? { "data-quiet": "" } : {})}
      // Not `disabled`: the keyboard would fall off the page.
      {...(off ? { "aria-disabled": true } : {})}
      onMouseDown={keepFocus}
      onClick={(e) => {
        if (off !== true) onClick(e);
      }}
      {...(guard === undefined ? {} : { ...guard.keys, onBlur: guard.release })}
    >
      {children}
    </button>
  );
}

const KEYS: ReadonlyArray<readonly [label: string, name: string, data: string]> = [
  ["\u2191", "Up", "\u001b[A"],
  ["\u2193", "Down", "\u001b[B"],
  ["Tab", "Tab", "\t"],
  ["Esc", "Escape", "\u001b"],
];

/** The phone's way to type. What is written goes to the program and is kept nowhere. */
function Typing({ password, send }: { password: boolean; send(data: string): boolean }): ReactElement {
  const field = useRef<HTMLInputElement | null>(null);
  const [lost, setLost] = useState(false);
  const submit = (e: FormEvent): void => {
    e.preventDefault();
    const el = field.current;
    if (el === null) return;
    const ok = send(`${el.value}\r`);
    setLost(!ok);
    if (ok) el.value = "";
  };
  return (
    <form className="kb-run__type" data-testid="run-type" autoComplete="off" onSubmit={submit}>
      {/* A field of its own for each: what was begun as an answer never shows in the clear what follows, nor the other way round. */}
      <input
        key={password ? "password" : "answer"}
        ref={field}
        type={password ? "password" : "text"}
        aria-label={password ? "Password" : "Answer for the program"}
        placeholder={password ? "Password" : "Write an answer"}
        autoComplete="off"
        autoCapitalize="off"
        autoCorrect="off"
        spellCheck={false}
      />
      <button type="submit" className="kb-run__btn" data-main="" onMouseDown={keepFocus}>
        {password ? "Send" : "Enter"}
      </button>
      {password ? null : (
        <span className="kb-run__keys" role="group" aria-label="Keys">
          {KEYS.map(([label, name, data]) => (
            <button key={name} type="button" className="kb-run__btn" aria-label={name} onMouseDown={keepFocus} onClick={() => setLost(!send(data))}>
              {label}
            </button>
          ))}
        </span>
      )}
      {lost ? (
        <p className="kb-run__note" data-tone="bad" role="alert">
          Not sent: there is no connection.
        </p>
      ) : null}
    </form>
  );
}
