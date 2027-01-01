// CMDPALETTE: the searchable, grouped command list. ONE component behind the
// desktop dialog (`CommandPalette`) and the phone's sheet
// (`phone/CommandSheet`), so both send through the same paths. Search is a combobox
// over a listbox; an entry with args swaps the list for a small inline form.

import { useId, useMemo, useState, type KeyboardEvent, type ReactElement } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import { useIdentity } from "../../../hooks/useArtifactHost";
import { useConfirm } from "../../../components/ConfirmProvider";
import { toast } from "../../../lib/toast";
import { CAPTION } from "../../phone/planSend";
import type { Drive } from "../../phone/driveApi";
import { termCommandsQueryOptions } from "../settings/useTermCommands";
import { effectiveCatalogue, forHarness, type Effective, groupEntries, provenanceCaption, searchEntries, toKeystrokes, type Entry, type Keystrokes } from "../catalog";
import { paletteChordLabel, usePaletteChord } from "./paletteChord";
import { sendEntry, unsendable } from "./sendEntry";
import "./palette.css";

type Kept<T = string> = readonly [value: T, set: (next: T) => void];

/** The argument form as it is kept: the entry, and what is typed for it. */
interface FormText {
  id: string;
  values: Record<string, string>;
}

export interface CommandListProps {
  termId: string;
  harness: string;
  variant: "dialog" | "sheet";
  /** CMDSHEET: the phone dock's viewer id, so a send carries the same `viewer` the key bar does (absent = none, as before). */
  viewer?: string | null;
  /** The text reached the pane (sent, or pasted with the Enter refused). `from`: what had the focus when it was sent. */
  onSent?: (from: Element | null) => void;
  /** Called when the Edit commands link is followed. */
  onNavigate?: () => void;
  autoFocus?: boolean;
  /** Where the search and the open argument form are kept, for a list that must not lose them (absent: they go with the list). */
  search?: Kept;
  form?: Kept;
  /** Where it is kept that a send is under way: with the form it must outlive the list, or it could be sent twice. */
  sending?: Kept<boolean>;
  /**
   * BPHONE (sheet variant only, default false): the search field sits behind a Search toggle
   * (`aria-expanded`) and is not rendered, so not tabbable, while hidden. The landscape phone
   * uses it so three 44 px rows fit the capped sheet.
   */
  searchToggle?: boolean;
}

/** Give the key back to the phone's input proxy; a no-op without direct typing (no proxy element). */
export function refocusTermInput(): void {
  document.querySelector<HTMLElement>("[data-kb-term-input]")?.focus({ preventScroll: true });
}

/** Plain-text preview of what an entry sends. */
export function previewOf(e: Entry): string {
  const ks = toKeystrokes(e);
  if (ks.kind === "text") return ks.text;
  if (ks.kind === "keys") return ks.keys.join(" ");
  if (ks.kind === "incomplete") return e.item.text ?? "";
  return "(invalid entry)";
}

function modeBadge(e: Entry): "paste" | "run" | "keys" {
  if (e.item.kind === "chord") return "keys";
  return e.item.mode === "run" ? "run" : "paste";
}

function blank(v: string | undefined): boolean {
  return v === undefined || v.trim() === "";
}

/** The effective catalogue (the settings unit's query, gated on the terminal tier); shipped defaults while it has no data. */
function useCatalogue(): { catalogue: Effective; fallback: boolean } {
  const identity = useIdentity();
  const q = useQuery({ ...termCommandsQueryOptions, enabled: identity?.terminal_admitted === true });
  const shipped = useMemo(() => effectiveCatalogue(null), []);
  if (q.data === undefined || q.isError) return { catalogue: shipped, fallback: true };
  return { catalogue: q.data as unknown as Effective, fallback: false };
}

export function CommandList(props: CommandListProps): ReactElement {
  const { termId, harness, variant, viewer = null, onSent, onNavigate, autoFocus } = props;
  const toggle = variant === "sheet" && props.searchToggle === true;
  const sheet = variant === "sheet";
  const uid = useId();
  const confirm = useConfirm();
  const { catalogue, fallback } = useCatalogue();
  const chord = usePaletteChord();
  const ownSearch = useState("");
  const [query, setQuery] = props.search ?? ownSearch;
  // A kept search is shown, not only its effect on the list. It takes no focus: only a press on the toggle does.
  const [searchOpen, setSearchOpen] = useState(query !== "");
  const [searchPressed, setSearchPressed] = useState(false);
  const showSearch = !toggle || searchOpen;
  const [active, setActive] = useState(0);
  const ownForm = useState("");
  const [formText, setFormText] = props.form ?? ownForm;
  // The reader opened the form just now: one that came back with its text takes no focus.
  const [opened, setOpened] = useState(false);
  const ownBusy = useState(false);
  const [busy, setBusy] = props.sending ?? ownBusy;

  const entries = useMemo(() => forHarness(catalogue, harness), [catalogue, harness]);
  const form = formText === "" ? null : (JSON.parse(formText) as FormText);
  const pending = form === null ? null : (entries.find((e) => e.item.id === form.id) ?? null);
  const values = form?.values ?? {};
  const searching = query.trim() !== "";
  const rows = useMemo(() => (searching ? searchEntries(entries, query) : entries), [entries, query, searching]);
  const groups = useMemo(() => (searching ? [{ id: "results", label: "Results", entries: rows }] : groupEntries(rows)), [rows, searching]);
  const activeIdx = rows.length === 0 ? -1 : Math.min(active, rows.length - 1);
  const optId = (i: number): string => `${uid}-opt-${i}`;

  async function doSend(ks: Keystrokes): Promise<void> {
    if (busy) return;
    setBusy(true);
    const from = document.activeElement;
    const drive: Drive = { termId, harness, viewer, confirm };
    const r = await sendEntry(drive, ks);
    setBusy(false);
    // The text is in the terminal: what was kept for it is done with.
    if (r.kind === "sent" || r.kind === "refused") {
      props.form?.[1]("");
      props.search?.[1]("");
    }
    if (r.kind === "sent") onSent?.(from);
    else if (r.kind === "refused") {
      toast.err(CAPTION.enterRefused(r.detail));
      onSent?.(from);
    } else if (r.kind === "error") toast.err(r.detail);
  }

  function activate(e: Entry): void {
    if (busy) return;
    if ((e.item.args ?? []).length > 0) {
      const init: Record<string, string> = {};
      for (const a of e.item.args ?? []) init[a.name] = a.default ?? "";
      setFormText(JSON.stringify({ id: e.item.id, values: init } satisfies FormText));
      setOpened(true);
      return;
    }
    void doSend(toKeystrokes(e));
  }

  function onSearchKey(ev: KeyboardEvent<HTMLInputElement>): void {
    if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      ev.preventDefault();
      if (rows.length === 0) return;
      const d = ev.key === "ArrowDown" ? 1 : -1;
      setActive((activeIdx + d + rows.length) % rows.length);
    } else if (ev.key === "Enter" && !ev.nativeEvent.isComposing) {
      ev.preventDefault();
      if (activeIdx >= 0) activate(rows[activeIdx]);
    }
  }

  const editLink = (
    <Link className="kb-cmdp__edit" to="/settings#terminal-commands" onClick={onNavigate}>
      Edit commands
    </Link>
  );

  if (pending !== null) {
    const args = pending.item.args ?? [];
    const given: Record<string, string> = {};
    for (const a of args) if (!blank(values[a.name])) given[a.name] = values[a.name];
    const ks = toKeystrokes(pending, given);
    const reason = ks.kind === "invalid" ? unsendable(ks) : null;
    const missing = args.some((a) => blank(values[a.name]));
    const disabled = busy || missing || ks.kind !== "text";
    const submit = (): void => {
      if (!disabled) void doSend(ks);
    };
    return (
      <div className={`kb-cmdp kb-cmdp--${variant}`} data-testid="kb-cmdp">
        <form
          className="kb-cmdp__form"
          aria-label={`Arguments for ${pending.item.label}`}
          onSubmit={(ev) => {
            ev.preventDefault();
            submit();
          }}
        >
          <p className="kb-cmdp__formtitle">{pending.item.label}</p>
          {args.map((a, i) => (
            <label key={a.name} className="kb-cmdp__field">
              <span>{a.name}</span>
              <textarea
                rows={1}
                value={values[a.name] ?? ""}
                placeholder={a.hint}
                // eslint-disable-next-line jsx-a11y/no-autofocus
                autoFocus={i === 0 && opened}
                onChange={(ev) => setFormText(JSON.stringify({ id: pending.item.id, values: { ...values, [a.name]: ev.target.value } } satisfies FormText))}
                onKeyDown={(ev) => {
                  if (ev.key === "Enter" && !ev.shiftKey && !ev.nativeEvent.isComposing) {
                    ev.preventDefault();
                    submit();
                  }
                }}
              />
            </label>
          ))}
          <p className="kb-cmdp__preview" data-testid="kb-cmdp-formpreview">
            {ks.kind === "text" ? ks.text : ""}
          </p>
          {reason !== null && (
            <p role="alert" className="kb-cmdp__alert">
              {reason}
            </p>
          )}
          <div className="kb-cmdp__formbtns">
            <button
              type="button"
              className="kb-cmdp__btn"
              // The sheet never takes focus from the input proxy (the soft keyboard must not drop).
              tabIndex={sheet ? -1 : undefined}
              onPointerDown={sheet ? (ev) => ev.preventDefault() : undefined}
              onMouseDown={sheet ? (ev) => ev.preventDefault() : undefined}
              onClick={() => {
                setFormText("");
                if (sheet) refocusTermInput();
              }}
            >
              Back
            </button>
            <button type="submit" className="kb-cmdp__btn kb-cmdp__btn--go" disabled={disabled}>
              Send
            </button>
          </div>
        </form>
      </div>
    );
  }

  let offset = 0;
  return (
    <div className={`kb-cmdp kb-cmdp--${variant}`} data-testid="kb-cmdp">
      {toggle && (
        <button
          type="button"
          className="kb-cmdp__searchtoggle"
          data-testid="kb-cmdp-searchtoggle"
          aria-expanded={searchOpen}
          aria-controls={searchOpen ? `${uid}-search` : undefined}
          onPointerDown={(ev) => ev.preventDefault()}
          onMouseDown={(ev) => ev.preventDefault()}
          onClick={() => {
            if (searchOpen) {
              // Hiding the field drops the filter with it, and the key goes back to the proxy.
              setQuery("");
              setActive(0);
              setSearchOpen(false);
              refocusTermInput();
            } else {
              setSearchPressed(true);
              setSearchOpen(true);
            }
          }}
        >
          Search
        </button>
      )}
      {showSearch && (
        <input
          className="kb-cmdp__search"
          id={`${uid}-search`}
          type="search"
          role="combobox"
          aria-label="Search commands"
          aria-expanded="true"
          aria-controls={`${uid}-list`}
          aria-activedescendant={activeIdx >= 0 ? optId(activeIdx) : undefined}
          aria-autocomplete="list"
          placeholder="Search commands"
          value={query}
          // eslint-disable-next-line jsx-a11y/no-autofocus
          autoFocus={autoFocus || (toggle && searchPressed)}
          onChange={(ev) => {
            setQuery(ev.target.value);
            setActive(0);
          }}
          onKeyDown={onSearchKey}
        />
      )}
      {fallback && <p className="kb-cmdp__caption">Showing shipped commands</p>}
      <div className="kb-cmdp__scroll">
        <div id={`${uid}-list`} role="listbox" aria-label="Commands" className="kb-cmdp__list">
          {groups.map((g) => {
            const base = offset;
            offset += g.entries.length;
            return (
              <div key={g.id} role="group" aria-labelledby={`${uid}-g-${g.id}`} className="kb-cmdp__group">
                <p id={`${uid}-g-${g.id}`} className="kb-cmdp__ghead">
                  {g.label}
                </p>
                {g.entries.map((e, j) => {
                  const i = base + j;
                  const badge = modeBadge(e);
                  return (
                    <div
                      key={e.item.id}
                      id={optId(i)}
                      role="option"
                      aria-selected={i === activeIdx}
                      className="kb-cmdp__row"
                      data-active={i === activeIdx ? "" : undefined}
                      data-testid="kb-cmdp-row"
                      title={provenanceCaption(e.item)}
                      onMouseDown={(ev) => ev.preventDefault()}
                      onClick={() => {
                        setActive(i);
                        activate(e);
                      }}
                    >
                      <span className="kb-cmdp__label">{e.item.label}</span>
                      <span className={`kb-cmdp__badge kb-cmdp__badge--${badge}`}>{badge}</span>
                      {e.item.description !== undefined && <span className="kb-cmdp__desc">{e.item.description}</span>}
                      {e.item.unverified === true && (
                        <span className="kb-cmdp__prov" data-testid="kb-cmdp-prov">
                          unverified
                        </span>
                      )}
                      <code className="kb-cmdp__preview">{previewOf(e)}</code>
                    </div>
                  );
                })}
              </div>
            );
          })}
        </div>
        {rows.length === 0 && (
          <p className="kb-cmdp__empty">{searching ? "No match" : `No commands for ${harness}`}</p>
        )}
      </div>
      <div className="kb-cmdp__foot">
        {editLink}
        {variant === "dialog" && chord !== "off" && <span className="kb-cmdp__hint">{paletteChordLabel(chord)}</span>}
      </div>
    </div>
  );
}
