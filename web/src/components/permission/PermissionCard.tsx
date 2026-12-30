// PERMCARD - the one card of a permission question of Claude Code or omp, on every page and at every width: what the
// agent wants to do in one sentence, the exact command or path under it, a mark where the act is hard to undo, what kb
// does not know, and the answers. It only draws: the facts come from `lib/permissionWords.ts`, and each page keeps
// its own way to answer, with its own guards. Every string is a text node.

import { useState, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { HARD_ACT_WORDS } from "../../lib/permissionActs";
import { charsText, type PermissionFacts } from "../../lib/permissionWords";
import "./permission.css";

export interface PermissionAnswer {
  id: string;
  testId: string;
  label: ReactNode;
  /** The spoken name. */
  aria: string;
  /** Allow once and Deny keep their place, whatever else is there; the others follow, each on a line of its own. */
  place: "allow" | "deny" | "other" | "move";
  /** Cannot be pressed. `soft`: it keeps the keyboard all the same. */
  off: boolean;
  soft?: boolean;
  press: () => void;
}

/** How a press reaches its button: a plain click, unless the page has its own (`useTapPress`). */
export type BindPress = (id: string, press: () => void) => object;
const onClick: BindPress = (_id, press) => ({ onClick: press });

/** What is longer than this is folded. */
export const FOLD_LINES = 8;
export const FOLD_CHARS = 600;
/** A prompt as the terminal shows it has its options under the command: it folds later. */
export const FOLD_SCREEN = { lines: 16, chars: 1200 } as const;

/** The start of a long text, or null for one that is shown at once. */
export function foldedText(text: string, max: { lines: number; chars: number }): string | null {
  const lines = text.split("\n");
  const chars = [...text];
  if (lines.length <= max.lines && chars.length <= max.chars) return null;
  return [...lines.slice(0, max.lines).join("\n")].slice(0, max.chars).join("");
}

const linesText = (n: number): string => (n === 1 ? "" : `, ${n} lines`);

export interface PermissionTextProps {
  text: string | undefined;
  testId: string;
  id?: string;
  label?: string;
  max?: { lines: number; chars: number };
  /** Another text that takes this one's place is read out. */
  live?: boolean;
  tabIndex?: number;
  bind?: BindPress;
}

/** The text in full, or its start and a button that says how long it is. */
export function PermissionText({ text, testId, id, label, max = { lines: FOLD_LINES, chars: FOLD_CHARS }, live, tabIndex, bind = onClick }: PermissionTextProps): ReactElement {
  // Another text starts folded again.
  const [openFor, setOpenFor] = useState<string | null>(null);
  const start = text === undefined ? null : foldedText(text, max);
  const open = start !== null && openFor === text;
  return (
    <>
      <pre
        className="kb-perm__text"
        id={id}
        data-testid={testId}
        data-folded={start !== null && !open ? "true" : undefined}
        aria-label={label}
        hidden={text === undefined}
        aria-live={live === undefined ? undefined : live ? "polite" : "off"}
      >
        {start === null || open ? text : `${start}\u2026`}
      </pre>
      {start !== null && text !== undefined ? (
        <button
          type="button"
          className="kb-perm__fold"
          data-testid="perm-fold"
          aria-expanded={open}
          tabIndex={tabIndex}
          {...bind("fold", () => setOpenFor(open ? null : text))}
        >
          {open ? "Show less" : `Show all: ${charsText([...text].length)}${linesText(text.split("\n").length)}`}
        </button>
      ) : null}
    </>
  );
}

export interface PermissionCardProps {
  facts: PermissionFacts;
  answers: readonly PermissionAnswer[];
  /** For the text: its test id, its name, when it folds, and whether a change of it is read out. */
  text: Pick<PermissionTextProps, "testId" | "id" | "label" | "max" | "live">;
  saysId?: string;
  saysTestId?: string;
  /** "status" where the card comes by itself, so that it is read out. */
  saysRole?: "status";
  /** Said when kb cannot tell whether the question still stands. */
  unsure?: string;
  /** Notes that come from the daemon, in its words, with their test id. */
  warn?: { testId: string; text: string };
  /** How the answers are given, where they do not say it by themselves. */
  how?: string;
  /** -1 where the keyboard belongs to something else. */
  tabIndex?: number;
  bind?: BindPress;
  /** The box around the answers, for a page that looks after the keyboard in it. */
  box?: (answers: ReactNode) => ReactNode;
  children?: ReactNode;
}

export function PermissionCard({ facts, answers, text, saysId, saysTestId = "perm-says", saysRole, unsure, warn, how, tabIndex, bind = onClick, box, children }: PermissionCardProps): ReactElement {
  const buttons: ReactNode[] = answers.map((a) => (
    <button
      key={a.id}
      type="button"
      className="kb-perm__answer"
      data-place={a.place}
      data-testid={a.testId}
      tabIndex={tabIndex}
      disabled={a.soft !== true && a.off}
      aria-disabled={a.soft === true ? a.off : undefined}
      aria-label={a.aria}
      title={a.place === "move" ? a.aria : undefined}
      {...bind(a.id, a.press)}
    >
      {a.label}
    </button>
  ));
  // Its place stays empty: no other answer comes to where it was.
  if (answers.length > 0 && !answers.some((a) => a.place === "allow")) {
    buttons.unshift(<span key="no-allow" className="kb-perm__slot" data-place="allow" aria-hidden="true" />);
  }
  return (
    <div className="kb-perm" data-testid="perm-card">
      {unsure !== undefined ? <p className="kb-perm__note">{unsure}</p> : null}
      <p className="kb-perm__says" id={saysId} data-testid={saysTestId} role={saysRole} dir="auto">
        {facts.says}
      </p>
      <PermissionText text={facts.text} tabIndex={tabIndex} bind={bind} {...text} />
      {facts.folder !== undefined ? (
        <p className="kb-perm__folder" data-testid="perm-folder">
          Folder: <span>{facts.folder}</span>
        </p>
      ) : null}
      {facts.acts.map((a) => (
        <p key={a} className="kb-perm__act" data-testid="perm-act" data-act={a}>
          <Icon.Warn aria-hidden="true" />
          {HARD_ACT_WORDS[a]}
        </p>
      ))}
      {warn !== undefined ? (
        <p className="kb-perm__warn" role="note" data-testid={warn.testId}>
          {warn.text}
        </p>
      ) : null}
      {facts.notes.map((n) => (
        <p key={n} className="kb-perm__note" data-testid="perm-note" dir="auto">
          {n}
        </p>
      ))}
      {buttons.length > 0 ? (box !== undefined ? box(buttons) : <div className="kb-perm__answers">{buttons}</div>) : null}
      {how !== undefined ? (
        <p className="kb-perm__note" data-testid="perm-how">
          {how}
        </p>
      ) : null}
      {children}
    </div>
  );
}
