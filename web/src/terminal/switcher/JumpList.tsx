// KEYJUMP: what the desktop list of terminals shows while it is open: a search field, the live terminals by state, the
// terminals, and a short group of actions. It is mounted for as long as the list is open, so what is chosen when it
// opens, the order of the rows and their numbers begin with it and end with it.
//
// The field is a combobox and the rows its listbox: the keyboard stays in the field, and the row that Enter opens is
// its active descendant. On a touch device the list has the keyboard instead, unless a key opened it: a field would
// bring the soft keyboard up. The keys are the same in both.
//
// Nothing moves under the operator's fingers: the rows and the numbers are held as they were at the opening
// (`holdOrder`), a terminal that ends keeps its row until the list closes, the numbers only step out of sight while
// there is text in the field, and the list keeps its width.
//
// In a window of one project or group it lists that one's terminals; a text finds the others too, under "Elsewhere",
// without a number (`more`). Opened to say who waits elsewhere, it lists those first and has no actions.

import { useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { Keycap } from "@kb/ui/Keycap";
import { RunTally } from "../charts";
import { coarsePointer } from "../focusIntent";
import { countRuns } from "../hub/runState";
import { ELSEWHERE, finds, holdOrder, inOrder, openingChoice, rowTexts, type HeldOrder } from "./jumpRows";
import { useJumpActions, type JumpAction } from "./jumpActions";
import type { SwitcherGroup, SwitcherModel, SwitcherRow } from "./switcherModel";

/** What the list says of a row to whoever draws it. */
export interface JumpRow {
  row: SwitcherRow;
  domId: string;
  active: boolean;
  /** It stands under the name of its project. */
  inProject: boolean;
  /** Its digit, while digits jump. */
  number: number | undefined;
  /** It is the terminal that was open before this one. */
  before: boolean;
}

interface Props {
  /** The id of the whole, which the button names. */
  id: string;
  model: SwitcherModel;
  /** The groups to list: the model's own, or the answers to `asking`. */
  groups: readonly SwitcherGroup[];
  /** What a text finds besides those: they are not listed, and have no numbers. */
  more?: readonly SwitcherGroup[];
  currentId: string | null;
  /** The terminal that was open before this one. */
  before: string | null;
  /** The other terminal of the page. */
  otherId: string | null;
  asking: boolean;
  /** The list says who waits outside this window. */
  elsewhere?: boolean;
  byKey: boolean;
  loading: boolean;
  failed: boolean;
  drawRow: (r: JumpRow) => ReactElement;
  onGo: (id: string, keyboard: boolean, beside?: boolean) => void;
  /** `refocus`: the keyboard goes back where it was. */
  onClose: (refocus: boolean) => void;
}

const NO_GROUPS: readonly SwitcherGroup[] = [];

type Item = { key: string; row: SwitcherRow; action?: undefined } | { key: string; action: JumpAction; row?: undefined };

/** `more` after `listed`: a group of both goes on in its place, and no terminal is there twice. */
function withMore(listed: readonly { key: string; label: string; rows: SwitcherRow[] }[], more: readonly SwitcherGroup[]): { key: string; label: string; rows: SwitcherRow[] }[] {
  const known = new Set(listed.flatMap((g) => g.rows.map((r) => r.id)));
  const out = listed.map((g) => ({ ...g }));
  for (const g of more) {
    const rows = g.rows.filter((r) => !known.has(r.id));
    if (rows.length === 0) continue;
    const same = out.find((o) => o.key === g.key);
    if (same) same.rows = [...same.rows, ...rows];
    else out.push({ key: g.key, label: g.label, rows });
  }
  return out;
}

const actionKey = (a: JumpAction): string => `action:${a.id}`;

export function JumpList(p: Props): ReactElement {
  const { id, model, asking, elsewhere = false, byKey, onGo, onClose } = p;
  const more = p.more ?? NO_GROUPS;
  const [query, setQuery] = useState("");
  /** The row the operator went to; null: the one the list chose. */
  const [at, setAt] = useState<string | null>(null);
  const field = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);

  const held = useRef<HeldOrder | null>(null);
  const chosen = useRef<string | null>(null);
  /** What each row said last, for a terminal that has ended since. */
  const last = useRef(new Map<string, SwitcherRow>());
  const order = holdOrder(held.current, p.groups);
  held.current = order;
  const every = [...model.flat, ...model.elsewhere];
  const listed = inOrder(order, p.groups, last.current, every);
  const all = listed.flatMap((g) => g.rows);
  if (chosen.current === null) chosen.current = (elsewhere ? all[0] : openingChoice(all, p.before))?.id ?? null;
  const can = useJumpActions(p.currentId, every.find((r) => r.current));

  const searching = query.trim() !== "";
  /** What a text finds: the terminals by group, then the actions. */
  const find = (text: string): { groups: typeof listed; actions: JumpAction[]; items: Item[] } => {
    const groups = (text.trim() === "" ? listed : withMore(listed, more))
      .map((g) => ({ ...g, rows: g.rows.filter((r) => finds(text, rowTexts(r))) }))
      .filter((g) => g.rows.length > 0);
    // The list that says who waits elsewhere is short: an action is there once its name is typed.
    const actions = asking || (elsewhere && text.trim() === "") ? [] : can.filter((a) => finds(text, [a.label]));
    const items: Item[] = [
      ...groups.flatMap((g) => g.rows.map((row): Item => ({ key: row.id, row }))),
      ...actions.map((action): Item => ({ key: actionKey(action), action })),
    ];
    return { groups, actions, items };
  };
  const { groups, actions, items } = find(query);
  const active = items.find((it) => it.key === (at ?? chosen.current)) ?? items[0];
  const activeAt = active === undefined ? -1 : items.indexOf(active);
  const domId = (key: string): string => `${id}-opt-${key}`;

  // The chosen row is brought into view when the list opens and when the operator moves to another one, never
  // because the rows changed: a list that was scrolled with the wheel stays where it is.
  const scrollAsked = useRef(true);
  const activeDomId = active === undefined ? null : domId(active.key);
  useEffect(() => {
    if (!scrollAsked.current || activeDomId === null) return;
    scrollAsked.current = false;
    document.getElementById(activeDomId)?.scrollIntoView?.({ block: "nearest" });
  });
  const goTo = (key: string | null): void => {
    // The same row again draws nothing, and a request left standing would be spent by the next change of data.
    if (key !== at && key !== active?.key) scrollAsked.current = true;
    setAt(key);
  };

  // Without a scroll: the browser would bring the box of the whole list into view.
  useEffect(() => {
    const to = !byKey && coarsePointer() ? list.current : field.current;
    to?.focus({ preventScroll: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once, when the list opens
  }, []);

  const type = (text: string): void => {
    setQuery(text);
    // The first one found; with the field empty again, the one the list opened with.
    goTo(text.trim() === "" ? null : (find(text).items[0]?.key ?? null));
  };
  const act = (a: JumpAction): void => {
    onClose(true);
    a.run();
  };
  const choose = (beside: boolean): void => {
    if (active?.row?.run === "ended") return;
    if (active?.row) onGo(active.row.id, true, beside);
    else if (active?.action) act(active.action);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.nativeEvent.isComposing) return;
    const n = items.length;
    const step = (to: number): void => {
      e.preventDefault();
      const it = items[to];
      if (it) goTo(it.key);
    };
    switch (e.key) {
      case "ArrowDown":
        return step((activeAt + 1) % Math.max(1, n));
      case "ArrowUp":
        return step((activeAt - 1 + n) % Math.max(1, n));
      case "Home":
        return step(0);
      case "End":
        return step(n - 1);
      case " ":
        // In the field it is a letter like the others.
        if (e.target === field.current) return;
        e.preventDefault();
        return choose(e.shiftKey);
      case "Enter":
        e.preventDefault();
        // The key that opened something still held down opens nothing more.
        if (!e.repeat) choose(e.shiftKey);
        return;
      case "Escape":
        e.preventDefault();
        e.stopPropagation();
        return onClose(true);
      case "Tab":
        // Opened by a key, the keyboard is back where it was; from the button it goes on to the next control.
        if (byKey) e.preventDefault();
        return onClose(true);
    }
    if (query !== "" || !/^[1-9]$/.test(e.key)) return;
    const digit = Number(e.key);
    const to = [...(order?.numbers ?? [])].find(([, num]) => num === digit)?.[0];
    // No row ever had this number: it is text.
    if (to === undefined) return;
    e.preventDefault();
    if (!e.repeat && all.some((r) => r.id === to && r.run !== "ended")) onGo(to, true);
  };

  const tally = useMemo(() => countRuns(model.flat.map((r) => r.run)), [model]);
  const says = p.loading
    ? "Loading terminals…"
    : p.failed
      ? "Cannot read the terminal list."
      : all.length === 0 && groups.length === 0
        ? asking
          ? "No other terminal to open beside this one."
          : model.elsewhere.length > 0
            ? "No terminals in this window."
            : "No running terminals."
        : searching
          ? items.length === 0
            ? "Nothing found."
            : ""
          : all.length === 1 && all[0].current
            ? "No other terminals."
            : "";
  const name = asking ? "Open beside this terminal" : elsewhere ? "Terminals elsewhere" : "Terminals";

  return (
    <div
      className="kb-term-switcher__pop"
      data-testid="kb-term-switcher-pop"
      id={id}
      onKeyDown={onKeyDown}
      // A press on a row leaves the keyboard in the field.
      onMouseDown={(e) => {
        if (e.target !== field.current) e.preventDefault();
      }}
    >
      {asking ? (
        <p className="kb-term-switcher__cap" data-testid="kb-term-switcher-asking">
          Which terminal opens beside this one?
        </p>
      ) : null}
      <div className="kb-term-switcher__find">
        <input
          ref={field}
          type="text"
          role="combobox"
          className="kb-term-switcher__field"
          data-testid="kb-term-switcher-field"
          aria-label={asking ? "Find a terminal to open beside this one" : "Find a terminal or an action"}
          placeholder={asking ? "Find a terminal" : "Find a terminal or an action"}
          aria-autocomplete="list"
          aria-expanded={items.length > 0}
          aria-controls={items.length > 0 ? `${id}-list` : undefined}
          aria-activedescendant={activeDomId ?? undefined}
          autoComplete="off"
          autoCorrect="off"
          autoCapitalize="off"
          spellCheck={false}
          value={query}
          onChange={(e) => type(e.target.value)}
        />
      </div>
      {all.length > 0 && !asking && !elsewhere ? (
        <div className="kb-term-switcher__tally" data-testid="kb-term-switcher-tally">
          <RunTally counts={tally} label="Live terminals by state" />
        </div>
      ) : null}
      {/* Always there, so that its words are announced when they come. */}
      <p className="kb-term-switcher__cap kb-term-switcher__says" role="status" data-testid="kb-term-switcher-says">
        {says}
      </p>
      {items.length > 0 ? (
        <div
          ref={list}
          id={`${id}-list`}
          role="listbox"
          tabIndex={-1}
          aria-label={name}
          aria-activedescendant={activeDomId ?? undefined}
          className="kb-term-switcher__list"
          data-testid="kb-term-switcher-list"
        >
          {groups.map((g, i) => (
            <div role="group" aria-labelledby={`${id}-g-${i}`} key={g.key}>
              <div id={`${id}-g-${i}`} role="presentation" className="kb-term-switcher__group" dir="auto">
                {g.label}
              </div>
              {g.rows.map((row) =>
                p.drawRow({
                  row,
                  domId: domId(row.id),
                  active: active?.key === row.id,
                  inProject: g.key !== ELSEWHERE && g.label === row.project,
                  number: query === "" ? order?.numbers.get(row.id) : undefined,
                  before: row.id === p.before && !row.current,
                }),
              )}
            </div>
          ))}
          {actions.length > 0 ? (
            <div role="group" aria-labelledby={`${id}-g-actions`} data-testid="kb-term-switcher-actions">
              <div id={`${id}-g-actions`} role="presentation" className="kb-term-switcher__group">
                Actions
              </div>
              {actions.map((a) => (
                <div
                  key={a.id}
                  id={domId(actionKey(a))}
                  role="option"
                  aria-selected={active?.key === actionKey(a)}
                  aria-keyshortcuts={a.keys}
                  className="kb-term-switcher__row kb-term-switcher__row--act"
                  data-testid="kb-term-switcher-act"
                  data-act={a.id}
                  data-active={active?.key === actionKey(a) ? "true" : undefined}
                  onClick={() => act(a)}
                >
                  <span className="kb-term-switcher__lead" aria-hidden="true">
                    {a.icon}
                  </span>
                  <span className="kb-term-switcher__title">{a.label}</span>
                  {a.keys !== undefined ? <Keycap text={a.keys} decorative className="kb-term-switcher__key" /> : null}
                </div>
              ))}
            </div>
          ) : null}
        </div>
      ) : null}
      {!asking && all.some((r) => !r.current && r.id !== p.otherId) ? (
        <p className="kb-term-switcher__cap kb-term-switcher__keys">Shift+Enter opens it beside this one.</p>
      ) : null}
    </div>
  );
}
