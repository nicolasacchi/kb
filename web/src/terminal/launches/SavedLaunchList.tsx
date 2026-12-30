// The "Saved" list on top of the launch dialog. A click (or Enter) starts one;
// its actions open under it: Rename in place, Edit (the dialog loads it into the
// form), turning its timer off, and Delete, which asks first. The arrow keys walk the rows, and only one
// row is a tab stop. A row that cannot start now (a launch under way, no room for
// another terminal) keeps its focus and its actions. What does not count as a
// press on a row is in rowGuards.ts and pressGuards.ts. The first three are shown, the
// rest behind one button: the projects under them (terminal/starts/) stay in sight.

import { useId, useRef, useState, type KeyboardEvent, type ReactElement, type Ref } from "react";
import { Icon } from "@kb/ui/icons";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { useNowTick } from "../../hooks/useNowTick";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { pressOf, type Press } from "../focusIntent";
import { TermLimitNote, useAtCap } from "../hub/TermLimitNote";
import { ignoreHeldPress } from "../pressGuards";
import type { TermLaunch } from "./launchesApi";
import { useSettledClick } from "./rowGuards";
import { runWords, timerWords, wentWrong, whenWords } from "./timer";
import { useLaunchActions, writeRefusal } from "./useLaunches";
import "./launches.css";

export const MAX_NAME_CHARS = 60;
/** How many are shown before "All saved launches". */
export const SAVED_SHORT = 3;

export function SavedLaunchList({
  items: every,
  launching,
  quiet = false,
  error,
  errorRef,
  onLaunch,
  onEdit,
}: {
  items: readonly TermLaunch[];
  launching: boolean;
  /** The view around it says itself that a launch waits, was refused or has no room. */
  quiet?: boolean;
  /** Why the last one did not start: the dialog's own message. */
  error: string | null;
  errorRef: Ref<HTMLParagraphElement>;
  onLaunch: (launch: TermLaunch, press: Press) => void;
  onEdit: (launch: TermLaunch) => void;
}): ReactElement {
  const acts = useLaunchActions();
  const now = useNowTick();
  const confirm = useConfirmOptional();
  const { atCap } = useAtCap();
  const titleId = useId();
  const [all, setAll] = useState(false);
  const items = all ? every : every.slice(0, SAVED_SHORT);
  const heading = useRef<HTMLHeadingElement>(null);
  const [cursor, setCursor] = useState<string | null>(null);
  const [opened, setOpened] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const stop = items.some((l) => l.id === cursor) ? cursor : items[0]?.id;
  const idle = !launching && !atCap;
  const counts = useSettledClick(items);

  const walk = (e: KeyboardEvent<HTMLUListElement>): void => {
    if (e.target instanceof HTMLInputElement) return;
    const rows = [...e.currentTarget.querySelectorAll<HTMLElement>("[data-saved]")];
    const at = rows.findIndex((r) => r.closest("li")?.contains(document.activeElement));
    const to =
      e.key === "ArrowDown"
        ? (at + 1) % rows.length
        : e.key === "ArrowUp"
          ? (at - 1 + rows.length) % rows.length
          : e.key === "Home"
            ? 0
            : e.key === "End"
              ? rows.length - 1
              : -1;
    if (at < 0 || to < 0) return;
    e.preventDefault();
    rows[to]?.focus();
  };

  /** The row's own button, for the focus after its name was edited. */
  const focusRow = (id: string): void =>
    queueMicrotask(() => document.querySelector<HTMLElement>(`[data-saved="${id}"]`)?.focus());

  const rename = async (l: TermLaunch, given: string): Promise<void> => {
    const name = given.trim();
    setRenaming(null);
    focusRow(l.id);
    if (name === "" || name === l.name) return;
    setRefusal(null);
    try {
      await acts.patch(l.id, { name });
    } catch (e) {
      setRefusal(writeRefusal(e));
    }
  };

  const timerOff = async (l: TermLaunch): Promise<void> => {
    setOpened(null);
    focusRow(l.id);
    setRefusal(null);
    try {
      await acts.patch(l.id, { timer_off: true });
    } catch (e) {
      setRefusal(writeRefusal(e));
    }
  };

  const remove = async (l: TermLaunch): Promise<void> => {
    if (confirm === null) return;
    // What the operator sees now is what is deleted: a change that arrives behind the question is refused.
    const seen = acts.rev();
    const ok = await confirm({
      title: "Delete saved launch",
      body: `"${l.name}" is deleted on every device. No terminal is ended.`,
      confirmLabel: "Delete",
    });
    if (!ok) return;
    setRefusal(null);
    try {
      await acts.remove(l.id, seen);
      heading.current?.focus();
    } catch (e) {
      setRefusal(writeRefusal(e));
    }
  };

  return (
    <section className="kb-saved" aria-labelledby={titleId} data-testid="launch-saved">
      <h3 ref={heading} id={titleId} tabIndex={-1} className="kb-saved__title">
        Saved
      </h3>
      {/* The keys only move the focus between the buttons inside. */}
      <ul className="kb-launch__rows kb-saved__rows" onKeyDownCapture={ignoreHeldPress} onKeyDown={walk}>
        {items.map((l) => (
          <li key={l.id} className="kb-saved__item" onFocus={() => setCursor(l.id)}>
            {renaming === l.id ? (
              <input
                className="kb-launch__search"
                data-testid="launch-saved-name"
                aria-label={`New name for ${l.name}`}
                maxLength={MAX_NAME_CHARS}
                defaultValue={l.name}
                ref={(el) => {
                  if (el !== null && document.activeElement !== el) el.focus();
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    void rename(l, e.currentTarget.value);
                  } else if (e.key === "Escape") {
                    // Ends the renaming, not the dialog.
                    e.preventDefault();
                    e.stopPropagation();
                    setRenaming(null);
                    focusRow(l.id);
                  }
                }}
                onBlur={() => setRenaming(null)}
              />
            ) : (
              <button
                type="button"
                className="kb-launch__row kb-saved__go"
                data-testid="launch-saved-row"
                data-saved={l.id}
                tabIndex={l.id === stop ? 0 : -1}
                aria-disabled={!idle}
                onClick={(e) => {
                  if (idle && counts(e)) onLaunch(l, pressOf(e));
                }}
              >
                <span className="kb-launch__row-title" dir="auto">
                  {l.name}
                </span>
                <span className="kb-launch__row-meta">
                  <Icon.Terminal aria-hidden="true" />
                  {[
                    launchHarnessLabel(l.harness),
                    ...(l.model !== undefined ? [l.model] : []),
                    ...(l.renderer === "fullscreen" ? ["full screen"] : []),
                    ...(l.prompt ? ["first prompt"] : []),
                  ].join(" · ")}
                </span>
                <code className="kb-launch__row-cwd">{l.cwd}</code>
                {l.timer !== undefined && (
                  <span className="kb-launch__row-meta kb-saved__clock" data-testid="launch-saved-timer">
                    <Icon.Clock aria-hidden="true" />
                    <span>
                      {`Starts ${timerWords(l.timer)}`}
                      {l.next_unix !== undefined && ` · next ${whenWords(l.next_unix, now)}`}
                    </span>
                  </span>
                )}
                {l.last !== undefined && (
                  <span className="kb-launch__row-meta kb-saved__last" data-testid="launch-saved-last" data-wrong={wentWrong(l.last) || undefined}>
                    {runWords(l.last, now)}
                  </span>
                )}
              </button>
            )}
            <button
              type="button"
              className="kb-saved__more"
              data-testid="launch-saved-more"
              tabIndex={l.id === stop ? 0 : -1}
              aria-label={`Actions for ${l.name}`}
              aria-expanded={opened === l.id}
              onClick={() => setOpened(opened === l.id ? null : l.id)}
            >
              <Icon.More aria-hidden="true" />
            </button>
            {opened === l.id && (
              <div role="group" aria-label={`Actions for ${l.name}`} className="kb-saved__acts" data-testid="launch-saved-acts">
                <button
                  type="button"
                  className="kb-launch__btn"
                  data-testid="launch-saved-rename"
                  onClick={() => {
                    setOpened(null);
                    setRenaming(l.id);
                  }}
                >
                  Rename
                </button>
                <button
                  type="button"
                  className="kb-launch__btn"
                  data-testid="launch-saved-edit"
                  onClick={() => {
                    setOpened(null);
                    onEdit(l);
                  }}
                >
                  Edit
                </button>
                {l.timer !== undefined && (
                  <button type="button" className="kb-launch__btn" data-testid="launch-saved-timeroff" onClick={() => void timerOff(l)}>
                    Turn the timer off
                  </button>
                )}
                {confirm !== null && (
                  <button type="button" className="kb-launch__btn" data-testid="launch-saved-delete" onClick={() => void remove(l)}>
                    Delete
                  </button>
                )}
              </div>
            )}
          </li>
        ))}
      </ul>
      {every.length > SAVED_SHORT && (
        <button
          type="button"
          className="kb-launch__btn kb-saved__all"
          data-testid="launch-saved-all"
          aria-expanded={all}
          onClick={() => setAll(!all)}
        >
          {all ? "Fewer" : `All saved launches (${every.length})`}
        </button>
      )}
      {launching && !quiet && (
        <p role="status" className="kb-launch__lead">
          Launching…
        </p>
      )}
      {error !== null && !quiet && (
        <p ref={errorRef} role="alert" className="kb-launch__err" data-testid="launch-error">
          {error}
        </p>
      )}
      {refusal !== null && (
        <p role="alert" className="kb-launch__err" data-testid="launch-saved-error">
          {refusal}
        </p>
      )}
      {atCap && !quiet && <TermLimitNote variant="launch" />}
    </section>
  );
}
