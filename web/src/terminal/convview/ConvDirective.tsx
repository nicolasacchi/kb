// CVRICH1 - the blocks of omp's `:::` directives: folds, callouts, tabs, columns, cards and the
// steps / stats / tree wrappers. ConvMarkdown builds a `DirView` per directive (titles and bodies
// are elements it already rendered through its leaf path, so the find marks them) and this file
// only lays them out. Nothing here is an HTML sink.
//
// STATE: a fold's open state and a tab group's selection live in a module map keyed by
// `${hitKey}:${n}` (n = the directive's document-order ordinal in its text), so they survive a
// remount of a virtualised row and a re-parse of a growing answer. The map is read during render
// and written only by a user action; it holds non-default values only.
//
// FIND: while the find's lead leaf sits in a part that a closed fold or an unselected tab hides,
// that part is shown and its control says why; the stored state is not touched.

import { createContext, useContext, useId, useReducer, useRef, type KeyboardEvent, type ReactElement, type ReactNode } from "react";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { keepFocus } from "./ConvText";
import type { CalloutKind } from "./mdDirectives";
import "./convDirective.css";

/** What a directive needs from its answer: the state key's base and the leaf that leads the find (-1: none). */
export interface DirMeta {
  hitKey: string;
  first: number;
}

export const ConvDirectiveContext = createContext<DirMeta | null>(null);

export interface DirPaneView {
  /** null when the pane has no title. */
  title: ReactNode | null;
  body: ReactNode;
  /** Half-open leaf range of the body (the part an unselected tab hides). */
  from: number;
  to: number;
}

export type DirView =
  | {
      type: "details";
      /** Document-order ordinal of the directive in its text. */
      n: number;
      title: ReactNode | null;
      body: ReactNode;
      /** Half-open leaf range of the body (the part a closed fold hides). */
      from: number;
      to: number;
    }
  | { type: "callout"; kind: CalloutKind; title: ReactNode | null; body: ReactNode; empty: boolean }
  | { type: "tabs"; n: number; panes: DirPaneView[] }
  | { type: "columns" | "cards"; panes: DirPaneView[] }
  | { type: "steps" | "stats" | "tree"; title: ReactNode | null; body: ReactNode };

// ----- state memory -----

const STATE_MAX = 500;
/** true = a fold is open; a number = the selected tab. Defaults (closed, tab 0) are not stored. */
const remembered = new Map<string, true | number>();

function remember(key: string, value: true | number | null): void {
  remembered.delete(key);
  if (value === null) return;
  remembered.set(key, value);
  if (remembered.size > STATE_MAX) {
    const oldest = remembered.keys().next().value;
    if (oldest !== undefined) remembered.delete(oldest);
  }
}

/** Test seam: forget every fold and tab state. */
export function __resetConvDirectiveState(): void {
  remembered.clear();
}

const HELD_TITLE = "Held open by find";

// ----- callout -----

const CALLOUT_LABEL: Record<CalloutKind, string> = {
  note: "Note",
  tip: "Tip",
  important: "Important",
  warning: "Warning",
  caution: "Caution",
  insight: "Insight",
};

/** The one callout box, shared by `:::KIND` and the `> [!KIND]` quote form. */
export function CalloutBox({
  kind,
  title,
  children,
}: {
  kind: CalloutKind;
  /** The title line; absent or null shows the kind's label. */
  title?: ReactNode;
  /** The body; absent or null draws the title line alone. */
  children?: ReactNode;
}): ReactElement {
  return (
    <div className="kb-cvmd__callout" data-kind={kind} data-testid="convmd-callout">
      <div className="kb-cvmd__callout-title">{title ?? CALLOUT_LABEL[kind]}</div>
      {children === null || children === undefined ? null : <div className="kb-cvmd__flow">{children}</div>}
    </div>
  );
}

// ----- fold -----

function Details({ view }: { view: Extract<DirView, { type: "details" }> }): ReactElement {
  const meta = useContext(ConvDirectiveContext);
  const phone = useContext(ConvPhoneContext);
  const [, rerender] = useReducer((x: number) => x + 1, 0);
  const key = `${meta?.hitKey ?? ""}:${view.n}`;
  const stored = remembered.get(key) === true;
  const first = meta?.first ?? -1;
  const held = !stored && first >= view.from && first < view.to;
  const open = stored || held;
  const toggle = (): void => {
    if (held) return;
    remember(key, stored ? null : true);
    rerender();
  };
  return (
    <div className="kb-cvmd__details" data-testid="convmd-details">
      <button
        type="button"
        className="kb-cvmd__summary"
        data-testid="convmd-summary"
        aria-expanded={open}
        aria-disabled={held ? true : undefined}
        title={held ? HELD_TITLE : undefined}
        onMouseDown={keepFocus}
        onClick={toggle}
      >
        <ConvIcon name="chevron" phone={phone} />
        <span className="kb-cvmd__summarytext">{view.title ?? "Details"}</span>
      </button>
      {open ? <div className="kb-cvmd__flow kb-cvmd__detailsbody">{view.body}</div> : null}
    </div>
  );
}

// ----- tabs -----

function Tabs({ view }: { view: Extract<DirView, { type: "tabs" }> }): ReactElement {
  const meta = useContext(ConvDirectiveContext);
  const [, rerender] = useReducer((x: number) => x + 1, 0);
  const tabs = useRef<Array<HTMLButtonElement | null>>([]);
  const id = useId();
  const count = view.panes.length;
  const key = `${meta?.hitKey ?? ""}:${view.n}`;
  const raw = remembered.get(key);
  const stored = typeof raw === "number" && raw < count ? raw : 0;
  const first = meta?.first ?? -1;
  const lead = view.panes.findIndex((p) => first >= p.from && first < p.to);
  const held = lead !== -1 && lead !== stored;
  const selected = held ? lead : stored;
  const select = (i: number, focus: boolean): void => {
    if (held) return;
    remember(key, i === 0 ? null : i);
    rerender();
    if (focus) tabs.current[i]?.focus();
  };
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    let next: number;
    if (e.key === "ArrowRight") next = (selected + 1) % count;
    else if (e.key === "ArrowLeft") next = (selected + count - 1) % count;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = count - 1;
    else return;
    // The tab strip owns these keys: the list behind it must not also scroll on Home / End.
    e.preventDefault();
    e.stopPropagation();
    select(next, true);
  };
  const pane = view.panes[selected];
  return (
    <div className="kb-cvmd__tabs" data-testid="convmd-tabs">
      <div className="kb-cvmd__tabstrip" role="tablist" onKeyDown={onKeyDown}>
        {view.panes.map((p, i) => (
          <button
            key={i}
            ref={(el) => {
              tabs.current[i] = el;
            }}
            type="button"
            role="tab"
            id={`${id}-t${i}`}
            className="kb-cvmd__tab"
            aria-selected={i === selected}
            aria-controls={`${id}-p`}
            aria-disabled={held ? true : undefined}
            title={held ? HELD_TITLE : undefined}
            tabIndex={i === selected ? 0 : -1}
            onMouseDown={keepFocus}
            onClick={() => select(i, false)}
          >
            {p.title ?? `Tab ${i + 1}`}
          </button>
        ))}
      </div>
      {pane ? (
        <div className="kb-cvmd__flow kb-cvmd__tabpanel" role="tabpanel" id={`${id}-p`} aria-labelledby={`${id}-t${selected}`}>
          {pane.body}
        </div>
      ) : null}
    </div>
  );
}

// ----- panes side by side, cards, and the list-shaped wrappers -----

function Panes({ view }: { view: Extract<DirView, { type: "columns" | "cards" }> }): ReactElement {
  const item = view.type === "columns" ? "kb-cvmd__column" : "kb-cvmd__card";
  return (
    <div className={`kb-cvmd__${view.type}`} data-testid={`convmd-${view.type}`}>
      {view.panes.map((p, i) => (
        <div key={i} className={item}>
          {p.title === null ? null : <div className="kb-cvmd__panetitle">{p.title}</div>}
          <div className="kb-cvmd__flow">{p.body}</div>
        </div>
      ))}
    </div>
  );
}

export function ConvDirective({ view }: { view: DirView }): ReactElement {
  switch (view.type) {
    case "details":
      return <Details view={view} />;
    case "tabs":
      return <Tabs view={view} />;
    case "callout":
      return (
        <CalloutBox kind={view.kind} title={view.title}>
          {view.empty ? null : view.body}
        </CalloutBox>
      );
    case "columns":
    case "cards":
      return <Panes view={view} />;
    default:
      // steps / stats / tree: the body's lists were already reshaped (or left as Markdown) by ConvMarkdown.
      return (
        <div className={`kb-cvmd__special kb-cvmd__special--${view.type}`} data-testid={`convmd-${view.type}`}>
          {view.title === null ? null : <div className="kb-cvmd__panetitle">{view.title}</div>}
          <div className="kb-cvmd__flow">{view.body}</div>
        </div>
      );
  }
}
