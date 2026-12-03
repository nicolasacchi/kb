// FUKEYBAR — operator quick replies: a chip row of canned messages.
//
// CMDKEYS: the chips are the daemon catalogue's `reply` items for the
// terminal's harness (source of truth, shared by every device and edited in
// Settings > Terminal commands). The browser-local list (`kb.term.quickReplies`)
// is only the FALLBACK while the catalogue is unavailable (loading, an error,
// no query client), and the one-shot Import in Settings moves it into the
// overlay. The two are never merged.
//
// A tap hands the text to the composer's own send path (`planSend`), so every
// guard applies: a reply starting with `/` or `@` is pasted only, a blocked
// session pastes and holds, a multi-line reply is refused without bracketed
// paste. Nothing here talks to the terminal itself.

import { QueryClientContext } from "@tanstack/react-query";
import { useContext, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Link, useInRouterContext } from "react-router-dom";
import { forHarness, type Effective } from "../commands/catalog";
import { useTermCommands } from "../commands/settings/useTermCommands";

export const REPLIES_KEY = "kb.term.quickReplies";
export const REPLIES_MAX = 6;
export const REPLY_MAX_CHARS = 200;
export const DEFAULT_REPLIES: readonly string[] = ["yes, proceed", "continue", "run the tests", "commit and push"];

/** Trim, drop blanks and over-long lines, cap the count. Pure. */
export function normalizeReplies(lines: readonly unknown[]): string[] {
  const out: string[] = [];
  for (const l of lines) {
    if (typeof l !== "string") continue;
    const t = l.trim();
    if (t === "" || t.length > REPLY_MAX_CHARS || /[\r\n]/.test(t)) continue;
    out.push(t);
    if (out.length >= REPLIES_MAX) break;
  }
  return out;
}

export function loadReplies(): string[] {
  try {
    const raw = localStorage.getItem(REPLIES_KEY);
    if (raw === null) return [...DEFAULT_REPLIES];
    const v: unknown = JSON.parse(raw);
    return Array.isArray(v) ? normalizeReplies(v) : [...DEFAULT_REPLIES];
  } catch {
    return [...DEFAULT_REPLIES];
  }
}

function saveReplies(list: string[]): void {
  try {
    localStorage.setItem(REPLIES_KEY, JSON.stringify(list));
  } catch {
    // storage full or blocked: the in-memory list still works this visit
  }
}

export interface QuickRepliesProps {
  /** Send this text exactly as the composer's Send would. */
  onSend: (text: string) => void;
  disabled?: boolean;
  /**
   * POLISH2 — a landscape phone: the chips render inside this element (the key
   * bar's scroller, after the keys) so keys and replies share one scrolling row.
   * Null/absent: the chips render in place, above the composer.
   */
  host?: HTMLElement | null;
  /** The terminal's harness: which catalogue replies are offered. */
  harness: string;
}

// Buttons act on click but never take focus on press (the soft keyboard stays up).
const keepFocus = {
  onPointerDown: (e: { preventDefault(): void }) => e.preventDefault(),
  onMouseDown: (e: { preventDefault(): void }) => e.preventDefault(),
};

interface Chip {
  label: string;
  text: string;
}

/**
 * The catalogue's reply chips for `harness`, in catalogue order: `reply` items
 * with no args and a single-line text. Null when the harness is not in the
 * catalogue at all (the fallback applies); an empty list when every reply was
 * hidden (the operator removed them).
 */
export function catalogueChips(c: Effective | undefined, harness: string): Chip[] | null {
  if (c === undefined || !c.harnesses || !Object.prototype.hasOwnProperty.call(c.harnesses, harness)) return null;
  const out: Chip[] = [];
  for (const e of forHarness(c, harness)) {
    const it = e.item;
    if (it.kind !== "reply" || (it.args?.length ?? 0) > 0) continue;
    const text = it.text ?? "";
    if (text.trim() === "" || /[\r\n]/.test(text)) continue;
    out.push({ label: it.label, text });
  }
  return out;
}

interface RowProps {
  chips: Chip[];
  edit: ReactNode;
  onSend: (text: string) => void;
  disabled: boolean;
  host: HTMLElement | null;
}

function ChipRow({ chips, edit, onSend, disabled, host }: RowProps) {
  const row = (
    <div className="kb-drive__replies" data-testid="kb-drive-replies" role="toolbar" aria-label="Quick replies">
      {chips.map((r, i) => (
        <button
          key={`${i}-${r.text}`}
          type="button"
          className="kb-drive__key"
          data-testid={`kb-drive-reply-${i}`}
          disabled={disabled}
          {...keepFocus}
          onClick={() => onSend(r.text)}
        >
          {r.label}
        </button>
      ))}
      {edit}
    </div>
  );
  return host ? createPortal(row, host) : row;
}

/** Catalogue mode's Edit: Settings > Terminal commands. */
function SettingsEditLink() {
  const routed = useInRouterContext();
  const props = {
    className: "kb-drive__key",
    "data-testid": "kb-drive-replies-edit",
    "aria-label": "Edit quick replies",
    ...keepFocus,
  };
  return routed ? (
    <Link to="/settings#terminal-commands" {...props}>
      Edit
    </Link>
  ) : (
    <a href="/settings#terminal-commands" {...props}>
      Edit
    </a>
  );
}

export function QuickReplies(props: QuickRepliesProps) {
  // Some trees (and tests) render the dock with no query client: the local list serves there.
  const client = useContext(QueryClientContext);
  return client === undefined ? <LocalReplies {...props} /> : <CatalogueReplies {...props} />;
}

function CatalogueReplies(props: QuickRepliesProps) {
  const { onSend, disabled = false, host = null, harness } = props;
  const q = useTermCommands();
  const chips = catalogueChips(q.isError ? undefined : (q.data as unknown as Effective | undefined), harness);
  if (chips === null) return <LocalReplies {...props} />;
  return <ChipRow chips={chips} edit={<SettingsEditLink />} onSend={onSend} disabled={disabled} host={host} />;
}

/** The browser-local list: the fallback while the catalogue is unavailable. */
function LocalReplies({ onSend, disabled = false, host = null }: QuickRepliesProps) {
  const [replies, setReplies] = useState<string[]>(loadReplies);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");

  if (editing) {
    return (
      <div className="kb-drive__replies kb-drive__replies--edit" data-testid="kb-drive-replies-editor">
        <textarea
          className="kb-drive__input"
          data-testid="kb-drive-replies-text"
          aria-label="Quick replies, one per line"
          rows={4}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
        />
        <button
          type="button"
          className="kb-drive__key"
          data-testid="kb-drive-replies-save"
          onClick={() => {
            const next = normalizeReplies(draft.split("\n"));
            setReplies(next);
            saveReplies(next);
            setEditing(false);
          }}
        >
          Save
        </button>
        <button
          type="button"
          className="kb-drive__key"
          data-testid="kb-drive-replies-cancel"
          onClick={() => setEditing(false)}
        >
          Cancel
        </button>
      </div>
    );
  }

  const edit = (
    <button
      type="button"
      className="kb-drive__key"
      data-testid="kb-drive-replies-edit"
      aria-label="Edit quick replies"
      {...keepFocus}
      onClick={() => {
        setDraft(replies.join("\n"));
        setEditing(true);
      }}
    >
      Edit
    </button>
  );
  return (
    <ChipRow
      chips={replies.map((r) => ({ label: r, text: r }))}
      edit={edit}
      onSend={onSend}
      disabled={disabled}
      host={host}
    />
  );
}
