// Answer from the list: a terminal that asks can be answered where it is listed, in its row of the Terminals
// page and in its hover card. The keys and their guards are the phone choice bar's, and so is the way an answer
// goes (`useAnswer.ts`); a harness whose prompts were never observed gets no button here either. What this adds:
// the prompt as the screen shows it, which is all one sees of the terminal here, and no buttons for a session
// the Dispatch board answers for, nor for one of which that is not known yet. A permission question has the one card
// (PERMCARD, `PermissionAsk.tsx`), also while the board has it: then the answer goes there.

import { useEffect, useId, useLayoutEffect, useRef, useState, type ReactElement, type ReactNode, type RefObject } from "react";
import { Icon } from "@kb/ui/icons";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import type { DispatchAct } from "../../api/dispatch";
import { useBoardPermission, useDispatchHolds } from "../../hooks/useDispatch";
import { UNSURE_COPY, askFacts } from "../asks";
import { AskBrowserButton } from "../browser/BrowserDoor";
import type { HubRow } from "../hub/termHub";
import { NEEDS_KIND_LABEL, asksPermission, deriveNeeds } from "../needs/needsYou";
import type { ChoiceButton } from "../phone/choiceKeys";
import { ignoreHeldPress } from "../pressGuards";
import { askingOf, isDigit, type Asking } from "./answerModel";
import { BoardPermission, KeyPermission } from "./PermissionAsk";
import { LOOK_LABEL, useAnswer } from "./useAnswer";
import "./answer.css";

export interface TermAnswerProps {
  row: HubRow;
  /**
   * `row`: under a row of the Terminals page. `card`: in the hover card, which says what is asked itself.
   * `panel`: under a conversation that is shown without its terminal.
   */
  place: "row" | "card" | "panel";
  /** Told while the answers show. Must keep its identity between renders. */
  onShown?: (shown: boolean) => void;
}

/** The answers of a terminal that asks; nothing, and no request, for any other. */
export function TermAnswer(props: TermAnswerProps): ReactElement | null {
  const asking = askingOf(props.row);
  return asking === null ? null : <Unheld {...props} asking={asking} />;
}

function Unheld(props: TermAnswerProps & { asking: Asking }): ReactElement | null {
  const { live } = props.asking;
  const board = useBoardPermission(asksPermission(live) ? live : null);
  const held = useDispatchHolds(live.session_id);
  if (board !== null) return <BoardPanel {...props} act={board} />;
  return held === false ? <AnswerPanel {...props} /> : null;
}

/** Tells the page that the answers show, for as long as they do. */
function useShown(onShown: ((shown: boolean) => void) | undefined): void {
  useLayoutEffect(() => {
    if (onShown === undefined) return;
    onShown(true);
    return () => onShown(false);
  }, [onShown]);
}

/** The card of a request that the Dispatch board has. */
function BoardPanel({ row, asking, place, onShown, act }: TermAnswerProps & { asking: Asking; act: DispatchAct }): ReactElement {
  const saysId = useId();
  const textId = useId();
  useShown(onShown);
  return (
    <div
      className={`kb-answer kb-answer--${place}`}
      data-testid="term-answer"
      data-term={row.term.id}
      role="group"
      aria-label={`Answer ${row.title}`}
      aria-describedby={`${saysId} ${textId}`}
      onClick={(e) => e.stopPropagation()}
    >
      <BoardPermission
        act={act}
        live={asking.live}
        ids="answer"
        title={row.title}
        tabIndex={place === "card" ? -1 : undefined}
        box={(answers) => <Keys className="kb-perm__answers">{answers}</Keys>}
        saysId={saysId}
        saysTestId="answer-question"
        textId={textId}
        textTestId="answer-screen"
      />
    </div>
  );
}

/** When `box` goes with the keyboard in it, it goes on from the row's link, or from the composer under them. */
function useFocusAfter(box: RefObject<HTMLElement | null>): void {
  useLayoutEffect(() => {
    const el = box.current;
    return () => {
      if (el === null || !el.contains(document.activeElement)) return;
      const link = el.closest("li")?.querySelector<HTMLElement>("a[data-term]") ?? el.closest("[data-kb-alone]")?.querySelector<HTMLElement>(".kb-drive__input");
      // Once the list has settled: a row that asks nothing any more may move in it, which drops the focus.
      queueMicrotask(() => {
        if (document.activeElement === null || document.activeElement === document.body) link?.focus({ preventScroll: true });
      });
    };
  }, [box]);
}

/** The keys. */
function Keys({ className = "kb-answer__keys", children }: { className?: string; children: ReactNode }): ReactElement {
  const box = useRef<HTMLDivElement>(null);
  useFocusAfter(box);
  return (
    <div ref={box} className={className} data-testid="answer-keys" onKeyDownCapture={ignoreHeldPress}>
      {children}
    </div>
  );
}

/** Reads the screen once more; it types nothing. */
function LookAgain({ of, tabIndex, onLook }: { of: string; tabIndex: number | undefined; onLook: () => void }): ReactElement {
  const box = useRef<HTMLButtonElement>(null);
  useFocusAfter(box);
  return (
    <button ref={box} type="button" tabIndex={tabIndex} className="kb-answer__key kb-answer__look" data-testid="answer-look" aria-label={`${LOOK_LABEL}, ${of}`} onClick={onLook}>
      {LOOK_LABEL}
    </button>
  );
}

const ICONS = { ArrowUp: Icon.ArrowUp, ArrowDown: Icon.ArrowDown } as const;

function AnswerPanel({ row, asking, place, onShown }: TermAnswerProps & { asking: Asking }): ReactElement {
  const { id, harness } = row.term;
  const confirm = useConfirmOptional();
  const answer = useAnswer({ termId: id, harness, viewer: null, confirm: confirm ?? (async () => false) }, asking);
  const { keys, lines, off } = answer;
  const [more, setMore] = useState(false);
  const askId = useId();
  const screenId = useId();
  // The first prompt is there to be read, like the row around it; only one that takes its place is read out.
  const [changes, setChanges] = useState(false);
  useEffect(() => {
    if (answer.whole) setChanges(true);
  }, [answer.whole]);

  useShown(onShown);

  // The hover card never takes the focus: there the buttons are the pointer's alone.
  const tabIndex = place === "card" ? -1 : undefined;
  const button = (b: ChoiceButton): ReactElement => {
    const G = b.icon === "ArrowUp" || b.icon === "ArrowDown" ? ICONS[b.icon] : null;
    return (
      <button
        key={b.id}
        type="button"
        tabIndex={tabIndex}
        className="kb-answer__key"
        data-testid={`answer-${b.id}`}
        // Not `disabled`: the button that was pressed keeps the keyboard.
        aria-disabled={off}
        aria-label={`${b.aria}, ${row.title}`}
        title={b.aria}
        onClick={() => answer.press(b)}
      >
        {G ? <G aria-hidden="true" /> : b.label}
      </button>
    );
  };

  const permission = asksPermission(asking.live);
  const asked = permission ? null : deriveNeeds(asking.live, undefined);
  const needs = place === "card" ? null : asked;
  return (
    <div
      className={`kb-answer kb-answer--${place}`}
      data-testid="term-answer"
      data-term={id}
      role="group"
      aria-label={`Answer ${row.title}`}
      // What the screen shows comes last and counts: the report above it can be older.
      aria-describedby={`${permission || needs !== null ? `${askId} ` : ""}${screenId}`}
      // Inside the hover card a click opens the terminal; an answer never does.
      onClick={(e) => e.stopPropagation()}
    >
      {permission ? (
        <>
          <KeyPermission
            live={asking.live}
            harness={harness}
            answer={answer}
            readOut={changes}
            ids="answer"
            title={row.title}
            tabIndex={tabIndex}
            box={(answers) => <Keys className="kb-perm__answers">{answers}</Keys>}
            saysId={askId}
            saysTestId="answer-question"
            textId={screenId}
            textTestId="answer-screen"
          />
          {/* Not the question: what the terminal shows where none is to be seen. */}
          {!answer.whole && !answer.busy && lines.length > 0 ? (
            <pre className="kb-answer__screen" data-testid="answer-tail">
              {lines.join("\n")}
            </pre>
          ) : null}
        </>
      ) : (
        <>
          {needs !== null ? (
            <p className="kb-answer__ask" id={askId} data-testid="answer-question">
              <span className="kb-answer__kind">{askFacts(asking.live).unsure ? UNSURE_COPY : NEEDS_KIND_LABEL[needs.kind]}</span>
              {needs.tool ? <span className="kb-answer__tool">{needs.tool}</span> : null}
              <span dir="auto">{needs.text}</span>
            </p>
          ) : null}
          {answer.options.length > 0 ? (
            <ol className="kb-answer__options" data-testid="answer-options" aria-label="Options">
              {answer.options.map((o, i) => (
                <li key={`${i}-${o}`} dir="auto">
                  {o}
                </li>
              ))}
            </ol>
          ) : null}
          {answer.how !== "" ? (
            <p className="kb-answer__how" data-testid="answer-how">
              {answer.how}
            </p>
          ) : null}
          {/* Read out when another prompt takes its place: the focus may be on a key of the old one. The end of a
              screen without a prompt is not. */}
          <pre
            className="kb-answer__screen"
            id={screenId}
            data-testid="answer-screen"
            hidden={lines.length === 0}
            aria-live={changes && answer.whole ? "polite" : "off"}
          >
            {lines.join("\n")}
          </pre>
          {keys.length > 0 ? (
            <Keys>
              {keys.filter(isDigit).map(button)}
              {more ? answer.more.map(button) : null}
              {answer.more.length > 0 ? (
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
            </Keys>
          ) : null}
        </>
      )}
      <p className="kb-answer__note">
        <span role="status" data-testid="answer-note">
          {answer.note}
        </span>
        {/* Every row that asks says it: not worth reading out. */}
        {answer.reading ? "Reading the screen\u2026" : null}
      </p>
      <AskBrowserButton termId={id} text={asked?.text} className="kb-answer__key" tabIndex={tabIndex} of={row.title} />
      {answer.look !== null ? <LookAgain of={row.title} tabIndex={tabIndex} onLook={answer.look} /> : null}
    </div>
  );
}
