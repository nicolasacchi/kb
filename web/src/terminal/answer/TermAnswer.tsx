// Answer from the list: a terminal that asks can be answered where it is listed, in its row of the Terminals
// page and in its hover card. The keys and their guards are the phone choice bar's (`phone/choiceKeys.ts`,
// `phone/driveApi.ts`), so a harness whose prompts were never observed gets no button here either.
//
// The danger is an answer to a question that is no longer there, so:
//
//   * an answer names its question (`askingOf`), and the daemon compares it with what the session asks in the
//     same request that writes the keys: a question that changed, or that has its answer already, gets none;
//   * one answer per question: after it the buttons stay off until the session asks something else or nothing;
//   * the buttons wait for a read of the screen that is newer than the question. "1" means what the prompt on
//     the screen says, and nobody may press it blind;
//   * Enter takes whatever the program has marked, so its button carries the words of that option, and the
//     daemon reads the screen again in the same request: with another option marked by then nothing is sent;
//   * a session the Dispatch board answers for has no buttons, nor one of which that is not known yet.
//
// Screen text is terminal bytes: a React text node, from the hover card's store (`peek/peekStore.ts`), never in
// a query cache. It is read twice per question (a prompt may be drawn a moment after it is reported) and after
// a move of the selection; nothing polls.

import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type MouseEvent,
  type ReactElement,
} from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { useDispatchHolds } from "../../hooks/useDispatch";
import { LIVE_SESSIONS_KEY } from "../../hooks/useLiveSessions";
import { toast } from "../../lib/toast";
import type { HubRow } from "../hub/termHub";
import { NEEDS_KIND_LABEL, deriveNeeds } from "../needs/needsYou";
import { loadPeek, type PeekEntry } from "../peek/peekStore";
import { STALE_PROMPT_COPY } from "../phone/ChoiceBar";
import { choiceKeysFor, type ChoiceButton } from "../phone/choiceKeys";
import {
  DriveError,
  PROMPT_ANSWERED_TYPE,
  PROMPT_CHANGED_TYPE,
  SCREEN_UNREAD_TYPE,
  SELECTION_MOVED_TYPE,
  sendKeys,
} from "../phone/driveApi";
import { askingOf, isDigit, markedOption, movesOnly, promptLines, rowKeys, type Asking } from "./answerModel";
import "./answer.css";

/** The second read of the screen, for a prompt that is drawn after the harness reported it. */
export const SCREEN_AGAIN_MS = 1500;
/** An answer that changed nothing by then: the terminal has to be looked at. */
export const ANSWER_LATE_MS = 10_000;

export const ANSWERED_COPY = "This question was answered already.";
export const MOVED_COPY = "The selection changed. Check it and answer again.";
export const UNREAD_COPY = "The screen cannot be read. Open the terminal to answer.";
const UNMARKED_COPY = "The selection cannot be seen here. Open the terminal to choose.";

export interface TermAnswerProps {
  row: HubRow;
  /** `row`: under a row of the Terminals page. `card`: in the hover card, which shows the screen itself. */
  place: "row" | "card";
  /** Told while the answers show. Must keep its identity between renders. */
  onShown?: (shown: boolean) => void;
}

/** The answers of a terminal that asks; nothing, and no request, for any other. */
export function TermAnswer(props: TermAnswerProps): ReactElement | null {
  const asking = askingOf(props.row);
  return asking === null ? null : <Unheld {...props} asking={asking} />;
}

function Unheld(props: TermAnswerProps & { asking: Asking }): ReactElement | null {
  return useDispatchHolds(props.asking.live.session_id) === false ? <AnswerPanel {...props} /> : null;
}

/** The screen of terminal `id`, read since question `key` was seen; null until then. */
function useAskedScreen(id: string, key: string, on: boolean): { entry: PeekEntry | null; again: () => void } {
  const [shot, setShot] = useState<{ key: string; entry: PeekEntry } | null>(null);
  const [round, setRound] = useState(0);
  useEffect(() => {
    if (!on) return;
    let showing = true;
    const read = (): void => {
      void loadPeek(id, { force: true }).then((entry) => {
        if (showing) setShot({ key, entry });
      });
    };
    read();
    const timer = window.setTimeout(read, SCREEN_AGAIN_MS);
    return () => {
      showing = false;
      window.clearTimeout(timer);
    };
  }, [id, key, on, round]);
  return { entry: shot !== null && shot.key === key ? shot.entry : null, again: () => setRound((n) => n + 1) };
}

const ICONS = { ArrowUp: Icon.ArrowUp, ArrowDown: Icon.ArrowDown } as const;

function AnswerPanel({ row, asking, place, onShown }: TermAnswerProps & { asking: Asking }): ReactElement {
  const { key, live, expect } = asking;
  const { id, harness } = row.term;
  const qc = useQueryClient();
  const confirm = useConfirmOptional();
  const plan = choiceKeysFor(harness, live.request);
  const { entry, again } = useAskedScreen(id, key, plan.mode === "keys");
  const [more, setMore] = useState(false);
  const [sending, setSending] = useState(false);
  /** The question that has its answer, and the one whose answer changed nothing in time. */
  const [done, setDone] = useState<string | null>(null);
  const [late, setLate] = useState<string | null>(null);
  const inFlight = useRef(false);
  const pressed = useRef<string | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const askId = useId();

  const answered = done === key;
  const unreadable = entry !== null && entry.error !== null;
  const off = sending || answered || entry === null;
  const lines = entry !== null && !unreadable ? promptLines(entry.lines) : [];
  const marked = markedOption(lines);
  const keys = rowKeys(plan, marked);
  const digits = keys.some(isDigit);

  useLayoutEffect(() => {
    if (onShown === undefined) return;
    onShown(true);
    return () => onShown(false);
  }, [onShown]);

  useEffect(() => {
    if (!answered) return;
    const timer = window.setTimeout(() => setLate(key), ANSWER_LATE_MS);
    return () => window.clearTimeout(timer);
  }, [answered, key]);

  // The answers go when the question does. The keyboard was on one of them: it goes on from the row's link.
  useLayoutEffect(() => {
    const el = box.current;
    return () => {
      if (el === null || !el.contains(document.activeElement)) return;
      const link = el.closest("li")?.querySelector<HTMLElement>("a[data-term]");
      // Once the list has settled: a row that asks nothing any more may move in it, which drops the focus.
      queueMicrotask(() => {
        if (document.activeElement === null || document.activeElement === document.body) link?.focus({ preventScroll: true });
      });
    };
  }, []);

  const send = async (b: ChoiceButton): Promise<void> => {
    if (inFlight.current || off) return;
    inFlight.current = true;
    setSending(true);
    try {
      const drive = { termId: id, harness, viewer: null, confirm: confirm ?? (async () => false) };
      const r = await sendKeys(drive, b.seq, b.seq.includes("Enter") && marked !== null ? { ...expect, marked } : expect);
      if (r.kind === "sent") {
        if (movesOnly(b)) again();
        else setDone(key);
      }
    } catch (e: unknown) {
      const type = e instanceof DriveError ? e.type : null;
      if (type === PROMPT_ANSWERED_TYPE) setDone(key);
      if (type === PROMPT_ANSWERED_TYPE || type === PROMPT_CHANGED_TYPE) {
        // The row shows what the session asks now, if it still asks.
        void qc.invalidateQueries({ queryKey: LIVE_SESSIONS_KEY });
        toast.err(type === PROMPT_ANSWERED_TYPE ? ANSWERED_COPY : STALE_PROMPT_COPY);
      } else if (type === SELECTION_MOVED_TYPE || type === SCREEN_UNREAD_TYPE) {
        // The row shows the screen as it is now, and Enter the option it would take.
        again();
        toast.err(type === SELECTION_MOVED_TYPE ? MOVED_COPY : UNREAD_COPY);
      } else toast.err(e instanceof DriveError ? e.detail : "Could not reach the terminal");
    } finally {
      inFlight.current = false;
      setSending(false);
    }
  };

  /** What a press on `b` is for: the question, and with Enter the option it takes. */
  const aim = (b: ChoiceButton): string => (b.seq.includes("Enter") ? `${key}|${marked ?? ""}` : key);
  const onPress = (e: MouseEvent, b: ChoiceButton): void => {
    // It changed between the press and the click: the finger was on the old one.
    if (e.detail > 0 && pressed.current !== null && pressed.current !== aim(b)) {
      toast.err(STALE_PROMPT_COPY);
      return;
    }
    void send(b);
  };

  // The hover card never takes the focus: there the buttons are the pointer's alone.
  const tabIndex = place === "card" ? -1 : undefined;
  const button = (b: ChoiceButton): ReactElement => {
    const G = b.icon === "ArrowUp" || b.icon === "ArrowDown" ? ICONS[b.icon] : null;
    const name = `${b.aria}, ${row.title}`;
    return (
      <button
        key={b.id}
        type="button"
        tabIndex={tabIndex}
        className="kb-answer__key"
        data-testid={`answer-${b.id}`}
        // Not `disabled`: the button that was pressed keeps the keyboard.
        aria-disabled={off}
        aria-label={name}
        title={b.aria}
        onPointerDown={() => {
          pressed.current = aim(b);
        }}
        onClick={(e) => onPress(e, b)}
      >
        {G ? <G aria-hidden="true" /> : b.label}
      </button>
    );
  };

  const needs = deriveNeeds(live, undefined);
  let note = "";
  if (plan.mode === "readonly") note = plan.hint;
  else if (sending) note = "Sending…";
  else if (answered) note = late === key ? "Answer sent, but it still waits. Open the terminal." : "Answer sent.";
  else if (entry === null) note = "Reading the screen…";
  else if (unreadable) note = UNREAD_COPY;
  else if (!digits && marked === null) note = UNMARKED_COPY;

  return (
    <div
      ref={box}
      className={`kb-answer kb-answer--${place}`}
      data-testid="term-answer"
      data-term={id}
      role="group"
      aria-label={`Answer ${row.title}`}
      {...(place === "row" && needs !== null ? { "aria-describedby": askId } : {})}
      // Inside the hover card a click opens the terminal; an answer never does.
      onClick={(e) => e.stopPropagation()}
    >
      {place === "row" && needs !== null ? (
        <p className="kb-answer__ask" id={askId} data-testid="answer-question">
          <span className="kb-answer__kind">{NEEDS_KIND_LABEL[needs.kind]}</span>
          {needs.tool ? <span className="kb-answer__tool">{needs.tool}</span> : null}
          <span dir="auto">{needs.text}</span>
        </p>
      ) : null}
      {plan.options.length > 0 ? (
        <ol className="kb-answer__options" data-testid="answer-options" aria-label="Options">
          {plan.options.map((o, i) => (
            <li key={`${i}-${o}`} dir="auto">
              {o}
            </li>
          ))}
        </ol>
      ) : null}
      {place === "row" && lines.length > 0 ? (
        <pre className="kb-answer__screen" data-testid="answer-screen">
          {lines.join("\n")}
        </pre>
      ) : null}
      {plan.mode === "keys" && !unreadable ? (
        <div className="kb-answer__keys" data-testid="answer-keys">
          {keys.filter(isDigit).map(button)}
          {more ? plan.more.map(button) : null}
          {plan.more.length > 0 ? (
            <button
              type="button"
              tabIndex={tabIndex}
              className="kb-answer__key"
              data-testid="answer-more"
              aria-expanded={more}
              aria-label={`${more ? "Fewer choices" : "More choices"}, ${row.title}`}
              title={more ? "Fewer choices" : "More choices"}
              onClick={() => setMore((v) => !v)}
            >
              {more ? <Icon.Minus aria-hidden="true" /> : "5-9"}
            </button>
          ) : null}
          {keys.filter((b) => !isDigit(b)).map(button)}
        </div>
      ) : null}
      <p className="kb-answer__note" role="status" data-testid="answer-note">
        {note}
      </p>
    </div>
  );
}
