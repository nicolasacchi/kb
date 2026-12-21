// TOOLVIEW - the typed reading of one tool call (the engine's `view`): a compact badge for the
// tool line and a body for under it. A diff is drawn with the one diff colouring the view has
// (`ConvDiff`), a todo list with read-only state marks, a delegation as one quiet line; a shell
// view is its badge only (the command is the line, the output is the result). Text nodes only.

import { Fragment, useContext, type ReactElement } from "react";
import type { ToolView } from "../../api/generated/ToolView";
import { ConvDiff } from "./ConvDiff";
import { ConvHighlightContext, ConvMarked, ConvText } from "./ConvText";
import type { LinkCtx } from "./convLinks";
import "./convToolView.css";

// TOOLVIEW - member types are derived from the union: the generated member names are not fixed.
export type DiffToolView = Extract<ToolView, { view: "diff" }>;
type TodoToolView = Extract<ToolView, { view: "todo" }>;
type DelegateToolView = Extract<ToolView, { view: "delegate" }>;
type DiffHunk = DiffToolView["hunks"][number];
type TodoEntry = TodoToolView["items"][number];

const plural = (n: number, word: string): string => `${n} ${word}${n === 1 ? "" : "s"}`;

/** "1.5k" style count (tokens). */
function countText(n: number): string {
  if (n < 1000) return String(n);
  if (n < 1_000_000) return `${(n / 1000).toFixed(n < 10_000 ? 1 : 0)}k`;
  return `${(n / 1_000_000).toFixed(1)}M`;
}

/** A duration in the coarsest unit that reads well; null when there is nothing to say. */
export function durationText(ms: number): string | null {
  if (!Number.isFinite(ms) || ms < 0) return null;
  if (ms < 1000) return `${Math.round(ms)} ms`;
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} s`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min`;
  return `${Math.round(m / 60)} h`;
}

/** `@@ -a +b @@` with an unknown side left out; null when neither start is known. */
function hunkHeader(hunk: DiffHunk): string | null {
  const o = typeof hunk.old_start === "number" ? ` -${hunk.old_start}` : "";
  const n = typeof hunk.new_start === "number" ? ` +${hunk.new_start}` : "";
  return o || n ? `@@${o}${n} @@` : null;
}

/** One hunk as unified text; a synthesized hunk has no line numbers, so no header. */
export function hunkText(hunk: DiffHunk, synthesized: boolean): string {
  const head = synthesized ? null : hunkHeader(hunk);
  const body = hunk.lines.join("\n");
  if (head === null) return body;
  return hunk.lines.length > 0 ? `${head}\n${body}` : head;
}

/** Size of the typed diff's text (every line and its newline), without building it. */
export function toolDiffChars(view: DiffToolView): number {
  let n = 0;
  for (const h of view.hunks) {
    const head = view.synthesized ? null : hunkHeader(h);
    if (head !== null) n += head.length + 1;
    for (const l of h.lines) n += l.length + 1;
  }
  return n;
}

function delegateParts(view: DelegateToolView): string[] {
  const out: string[] = [];
  if (view.agent_type) out.push(view.agent_type);
  if (view.status) out.push(view.status);
  if (typeof view.tool_calls === "number") out.push(plural(view.tool_calls, "tool call"));
  if (typeof view.tokens === "number") {
    out.push(view.tokens < 1000 ? plural(view.tokens, "token") : `${countText(view.tokens)} tokens`);
  }
  const took = typeof view.duration_ms === "number" ? durationText(view.duration_ms) : null;
  if (took) out.push(took);
  if (view.background) out.push("background");
  return out;
}

/** Whether the view has anything to draw under the tool line (a shell view never does). */
export function hasToolViewBody(view: ToolView): boolean {
  switch (view.view) {
    case "diff":
      return view.hunks.length > 0;
    case "todo":
      return view.items.length > 0;
    case "delegate":
      return delegateParts(view).length > 0;
    default:
      return false;
  }
}

interface BadgePart {
  text: string;
  tone?: "add" | "del" | "err";
}

function badgeParts(view: ToolView): BadgePart[] {
  const out: BadgePart[] = [];
  switch (view.view) {
    case "diff":
      if (view.added > 0) out.push({ text: `+${view.added}`, tone: "add" });
      if (view.removed > 0) out.push({ text: `-${view.removed}`, tone: "del" });
      break;
    case "shell":
      if (typeof view.exit === "number" && view.exit !== 0) out.push({ text: `exit ${view.exit}`, tone: "err" });
      if (view.interrupted) out.push({ text: "interrupted" });
      if (view.background) out.push({ text: "background" });
      break;
    case "todo":
      if (view.items.length > 0) {
        out.push({ text: `${view.items.filter((t) => t.state === "done").length}/${view.items.length} done` });
      }
      break;
    case "delegate":
      if (view.status) out.push({ text: view.status });
      if (typeof view.tool_calls === "number") out.push({ text: plural(view.tool_calls, "tool call") });
      break;
    default:
      break;
  }
  return out;
}

/** The compact summary on the tool line; nothing when the view has nothing worth a badge. */
export function ConvToolBadge({ view }: { view: ToolView }): ReactElement | null {
  const parts = badgeParts(view);
  if (parts.length === 0) return null;
  const sep = view.view === "diff" ? " " : " \u00b7 ";
  return (
    <span className="kb-cvtv__badge" data-testid="convtool-badge" data-view={view.view}>
      {parts.map((p, i) => (
        <Fragment key={i}>
          {i > 0 ? sep : null}
          <span className={p.tone ? `kb-cvtv__b kb-cvtv__b--${p.tone}` : "kb-cvtv__b"}>{p.text}</span>
        </Fragment>
      ))}
    </span>
  );
}

interface BodyProps<V> {
  view: V;
  ctx: LinkCtx;
  /** The find key of the view's own text (never the tool line's, which marks its own lead). */
  viewKey: string;
}

/** The lowered find query when this view holds the active hit, else "" (no lead to place). */
function useLeadNeedle(viewKey: string): string {
  const hl = useContext(ConvHighlightContext);
  const needle = hl.query.trim().toLowerCase();
  return hl.activeKey === viewKey && needle.length >= 2 ? needle : "";
}

function DiffBody({ view, ctx, viewKey }: BodyProps<DiffToolView>): ReactElement {
  const needle = useLeadNeedle(viewKey);
  const texts = view.hunks.map((h) => hunkText(h, view.synthesized));
  // The active mark goes to the first run holding the query: the path, else the first such line.
  const pathLeads = needle !== "" && !!view.path && view.path.toLowerCase().includes(needle);
  let leadHunk = -1;
  let leadLine = -1;
  if (needle !== "" && !pathLeads) {
    for (let h = 0; h < texts.length && leadHunk < 0; h += 1) {
      const at = texts[h].split("\n").findIndex((l) => l.toLowerCase().includes(needle));
      if (at >= 0) {
        leadHunk = h;
        leadLine = at;
      }
    }
  }
  return (
    <div className="kb-cvtv kb-cvtv--diff" data-testid="convtool-view" data-view="diff">
      {view.path ? (
        <div className="kb-cvtv__path" data-testid="convtool-path">
          <ConvText text={view.path} ctx={ctx} hitKey={viewKey} activeLead={pathLeads} />
        </div>
      ) : null}
      <pre className="kb-convview__raw kb-cvtv__diff" data-testid="convtool-diff">
        {texts.map((text, h) => (
          <span key={h} className="kb-cvtv__hunk" data-testid="convtool-hunk">
            <ConvDiff
              text={text}
              renderLine={(l, i) => <ConvMarked text={l} hitKey={viewKey} activeLead={h === leadHunk && i === leadLine} />}
            />
          </span>
        ))}
      </pre>
      {view.synthesized ? (
        <p className="kb-convview__note" data-testid="convtool-note">
          {"From the call's arguments"}
        </p>
      ) : null}
      {view.truncated ? (
        <p className="kb-convview__note" data-testid="convtool-note">
          Diff cut to 200 lines
        </p>
      ) : null}
    </div>
  );
}

const TODO_STATE_LABEL: Record<TodoEntry["state"], string> = {
  pending: "pending",
  active: "in progress",
  done: "done",
};

interface TodoRow {
  entry: TodoEntry;
  /** Position in the whole list (the lead mark is placed by it). */
  index: number;
}

function TodoBody({ view, ctx, viewKey }: BodyProps<TodoToolView>): ReactElement {
  const needle = useLeadNeedle(viewKey);
  const lead = needle === "" ? -1 : view.items.findIndex((t) => t.text.toLowerCase().includes(needle));
  // Grouped only when some item names a group; groups keep their first-seen order (null = unnamed).
  const groups = new Map<string | null, TodoRow[]>();
  view.items.forEach((entry, index) => {
    const name = entry.group || null;
    const rows = groups.get(name);
    if (rows) rows.push({ entry, index });
    else groups.set(name, [{ entry, index }]);
  });
  return (
    <div className="kb-cvtv kb-cvtv--todo" data-testid="convtool-view" data-view="todo">
      {[...groups].map(([name, rows]) => (
        <div key={name ?? ""} className="kb-cvtv__group" data-testid="convtool-group">
          {name !== null ? (
            <div className="kb-cvtv__grouphead" data-testid="convtool-grouphead">
              {name}
            </div>
          ) : null}
          <ul className="kb-cvtv__todos">
            {rows.map(({ entry, index }) => (
              <li key={index} className="kb-cvtv__todo" data-testid="convtool-todo" data-state={entry.state}>
                <span className="kb-cvtv__mark" role="img" aria-label={TODO_STATE_LABEL[entry.state]} />
                <span className="kb-cvtv__todotext">
                  <ConvText text={entry.text} ctx={ctx} hitKey={viewKey} activeLead={index === lead} />
                </span>
              </li>
            ))}
          </ul>
        </div>
      ))}
      {view.truncated ? (
        <p className="kb-convview__note" data-testid="convtool-note">
          List cut to 100 items
        </p>
      ) : null}
    </div>
  );
}

function DelegateBody({ view }: { view: DelegateToolView }): ReactElement {
  return (
    <div className="kb-cvtv kb-cvtv--delegate" data-testid="convtool-view" data-view="delegate">
      <p className="kb-cvtv__delegate" data-testid="convtool-delegate">
        {delegateParts(view).join(" \u00b7 ")}
      </p>
    </div>
  );
}

/** One typed view's body; null when it has none (see `hasToolViewBody`). `hitKey` is the tool item's. */
export function ConvToolView({ view, ctx, hitKey }: { view: ToolView; ctx: LinkCtx; hitKey: string }): ReactElement | null {
  if (!hasToolViewBody(view)) return null;
  const viewKey = `${hitKey}:v`;
  switch (view.view) {
    case "diff":
      return <DiffBody view={view} ctx={ctx} viewKey={viewKey} />;
    case "todo":
      return <TodoBody view={view} ctx={ctx} viewKey={viewKey} />;
    case "delegate":
      return <DelegateBody view={view} />;
    default:
      return null;
  }
}
