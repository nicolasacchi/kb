import { useCallback, useEffect, useId, useMemo, useReducer, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { Icon } from "./icons";
import { rovingIndex, rovingStop } from "./rowKeys";
import { useCloseRequest } from "./useCloseRequest";
import { loadLook, lookReady } from "./themes/looks";
import { loadRecentThemes, rememberTheme } from "./themes/recent";
import { KBC_THEME_FAMILIES, type KbcThemeEntry, type KbcThemeFamily } from "./themes/registry.gen";
import {
  DEFAULT_FAMILY,
  prefersLight,
  type ThemeAppearance,
  type ThemeHostOptions,
} from "./themes/apply";
import "./themepicker.css";

// V70-A7 / OL F2 — the theme picker, shared by both apps (D16 feature 3: a
// real sample, live-recolouring on arrow keys; Enter commits, Esc reverts).
//
// The live preview is one attribute on <html>, so arrowing down the family list
// repaints the whole app, this popover included. A look of an imported set is
// loaded first (`themes/looks.ts`), and the page stays as it is until it is here.
//
// THEMES - about ninety families, so the list is one short group on top (the
// current one, then the last used), one group for the kind the page is in, and
// one for the families that only have the other kind; and a field that narrows
// all of them by name.
//
// Two axes, deliberately separate: APPEARANCE commits immediately (the coarse,
// most-used control), while FAMILY is STAGED, previewed on hover/arrow and
// committed on Enter or click, reverted on Escape or on close.
//
// The component owns no storage. The host hands in a `controller` (how to
// persist + apply, how to preview, how to revert), so kb-code's prefs blob and
// kb's prefs blob are each written by their own module. Host-specific pieces
// ride slots: `sample` (kb-code's code/diff preview) and `extras` (kb-code's
// contrast + density controls).

const APPEARANCES: { value: ThemeAppearance; label: string; Glyph: typeof Icon.Sun }[] = [
  { value: "light", label: "Light", Glyph: Icon.Sun },
  { value: "dark", label: "Dark", Glyph: Icon.Moon },
  { value: "system", label: "System", Glyph: Icon.Contrast },
];

export interface ThemePickerController {
  /// The PERSISTED appearance / family (what Escape reverts to).
  appearance(): ThemeAppearance;
  family(): string;
  /// Persist + apply. Appearance commits immediately; family only on commit.
  setAppearance(appearance: ThemeAppearance): void;
  setFamily(family: string): void;
  /// Flip the attributes WITHOUT persisting (a preview).
  preview(family: string, appearance: ThemeAppearance): void;
  /// Re-apply the persisted prefs: the single revert path.
  revert(): void;
}

export interface ThemePickerProps {
  controller: ThemePickerController;
  /// Host engine options (kb-code's built-in family has no registry attribute).
  host?: ThemeHostOptions;
  onClose?(): void;
  /// Mobile: the same component as a bottom sheet. Only chrome differs.
  asSheet?: boolean;
  /// Embedded in a page (Settings) instead of floating: no global key
  /// handling, no close button, no hint line, rows commit on click and stay.
  inline?: boolean;
  /// List registry families flagged `lead` first (kb lists `kb-classic` first).
  leadFirst?: boolean;
  /// The receipt line when the staged family has no registry entry (kb-code's
  /// built-in family).
  builtinReceipt?: ReactNode;
  /// Host-specific live sample, rendered under the receipt.
  sample?: ReactNode;
  /// Host-specific controls, rendered under the sample. Gets the staged
  /// family so a control change can re-preview it.
  extras?: (ctx: { staged: string; appearance: ThemeAppearance }) => ReactNode;
}

type Kind = "light" | "dark";

interface Group {
  label: string;
  rows: readonly KbcThemeFamily[];
}

const lookOf = (f: KbcThemeFamily, kind: Kind): KbcThemeEntry | undefined => f.members.find((m) => m.appearance === kind);

/// Accents off, so `rose` finds Rosé Pine.
const plain = (text: string): string => text.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase().trim();

function groupsOf(families: readonly KbcThemeFamily[], top: readonly string[], kind: Kind, query: string): Group[] {
  const q = plain(query);
  const hit = (f: KbcThemeFamily): boolean => q === "" || plain(f.familyName).includes(q);
  const rest = families.filter((f) => !top.includes(f.family) && hit(f));
  const name = kind === "light" ? "Light" : "Dark";
  const other = kind === "light" ? "Dark" : "Light";
  return [
    { label: "Last used", rows: top.flatMap((id) => families.filter((f) => f.family === id && hit(f))) },
    { label: name, rows: rest.filter((f) => lookOf(f, kind)) },
    { label: `${other} only`, rows: rest.filter((f) => !lookOf(f, kind)) },
  ].filter((g) => g.rows.length > 0);
}

/// What a theme with one look means for the page, or null when it has both.
function oneLookNote(f: KbcThemeFamily | undefined, kind: Kind, chosen: boolean, standIn: string): string | null {
  const own = f?.members[0].appearance;
  if (!f || !own || f.members.some((m) => m.appearance !== own)) return null;
  const other = own === "dark" ? "light" : "dark";
  if (own === kind) return `Only a ${own} look. When the page is ${other}, ${standIn} is shown.`;
  return chosen
    ? `Only a ${own} look. The page is ${other} now, so ${standIn} is shown.`
    : `Only a ${own} look. Choosing it makes the page ${own}.`;
}

/// How long the pointer rests on a row before the page wears it: crossing the list repaints and loads nothing.
const HOVER_MS = 90;

export default function ThemePicker({
  controller,
  host,
  onClose,
  asSheet = false,
  inline = false,
  leadFirst = false,
  builtinReceipt,
  sample,
  extras,
}: ThemePickerProps) {
  // Read, not copied: what is persisted can change next to the picker (kb's Settings has a select of its own).
  const [, reread] = useReducer((n: number) => n + 1, 0);
  const appearance = controller.appearance();
  const committed = controller.family();
  const [staged, setStaged] = useState<string>(committed);
  const [query, setQuery] = useState("");
  const [failed, setFailed] = useState<string | null>(null);
  const close = useCallback(() => onClose?.(), [onClose]);
  const kind: Kind = appearance === "system" ? (prefersLight() ? "light" : "dark") : appearance;
  const baseId = useId();
  const rowId = (family: string): string => `${baseId}-${family}`;
  const listRef = useRef<HTMLDivElement>(null);

  const ordered = useMemo(
    () =>
      leadFirst
        ? [...KBC_THEME_FAMILIES.filter((f) => f.lead), ...KBC_THEME_FAMILIES.filter((f) => !f.lead)]
        : KBC_THEME_FAMILIES,
    [leadFirst],
  );
  // As it was when the picker opened: a row does not move away under the finger that chose it.
  const [top] = useState<readonly string[]>(() => [committed, ...loadRecentThemes().filter((f) => f !== committed)].slice(0, 5));
  const groups = useMemo(() => groupsOf(ordered, top, kind, query), [ordered, top, kind, query]);
  const families = useMemo(() => groups.flatMap((g) => g.rows.map((f) => f.family)), [groups]);

  const hover = useRef<{ family: string; timer: ReturnType<typeof setTimeout> } | null>(null);
  const endHover = useCallback(() => {
    if (hover.current) clearTimeout(hover.current.timer);
    hover.current = null;
  }, []);

  // A family without a look of the page's kind is shown, and chosen, in the one it has.
  const stage = useCallback(
    (family: string) => {
      endHover();
      setStaged(family);
      const f = KBC_THEME_FAMILIES.find((x) => x.family === family);
      const look = f && (lookOf(f, kind) ?? f.members[0]);
      controller.preview(family, look && look.appearance !== kind ? look.appearance : appearance);
      setFailed(null);
      if (look && !lookReady(look.id)) {
        void loadLook(look.id).then((ok) => {
          if (!ok) setFailed(family);
        });
      }
    },
    [appearance, controller, endHover, kind],
  );

  const commit = useCallback(
    (family: string) => {
      const f = KBC_THEME_FAMILIES.find((x) => x.family === family);
      controller.setFamily(family);
      if (f && !lookOf(f, kind)) controller.setAppearance(f.members[0].appearance);
      // The one before it too: the way back to it is then short.
      if (committed !== family) rememberTheme(committed);
      rememberTheme(family);
      reread();
    },
    [committed, controller, kind],
  );

  useEffect(() => {
    if (inline) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      if (e.key === "Escape") {
        e.preventDefault();
        controller.revert();
        close();
        return;
      }
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        if (families.length === 0) return;
        const down = e.key === "ArrowDown";
        const i = families.indexOf(staged);
        const next = families[i < 0 ? (down ? 0 : families.length - 1) : (i + (down ? 1 : families.length - 1)) % families.length];
        stage(next);
        listRef.current?.querySelector(`[data-kbc-theme-family="${next}"]`)?.scrollIntoView?.({ block: "nearest" });
        return;
      }
      if (e.key === "Enter") {
        e.preventDefault();
        const chosen = families.includes(staged) ? staged : families[0];
        if (chosen === undefined) return;
        commit(chosen);
        close();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [inline, families, staged, stage, commit, controller, close]);

  // Android Back dismisses the sheet picker like its Esc does: revert, then close.
  useCloseRequest(asSheet && !inline, () => {
    controller.revert();
    close();
  });

  // Unmount safety. Every dismissal path (Escape, the close button, an outside
  // click, a route change) lands here, so a staged-but-uncommitted preview can
  // never outlive the picker. Re-applying the PERSISTED prefs is correct
  // whether or not anything was staged (it is idempotent).
  const controllerRef = useRef(controller);
  controllerRef.current = controller;
  useEffect(() => {
    return () => {
      endHover();
      controllerRef.current.revert();
    };
  }, [endHover]);

  const chooseAppearance = (a: ThemeAppearance) => {
    controller.setAppearance(a);
    reread();
    // Keep any staged (uncommitted) family visible under the new appearance, if it has a look for it.
    const to: Kind = a === "system" ? (prefersLight() ? "light" : "dark") : a;
    const f = KBC_THEME_FAMILIES.find((x) => x.family === staged);
    if (staged === controller.family()) return;
    if (f && lookOf(f, to)) controller.preview(staged, a);
    else setStaged(controller.family());
  };

  // Inline has no Esc or close to end a preview: leaving the list, by mouse or by keyboard, snaps back to what is
  // persisted.
  const endInlinePreview = () => {
    endHover();
    setFailed(null);
    setStaged(controller.family());
    controller.revert();
  };

  // Inline has no window key handler: the list is one tab stop, the arrows move the focus and focus previews.
  const onInlineListKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape" && staged !== controller.family()) {
      e.preventDefault();
      endInlinePreview();
      return;
    }
    const rows = Array.from(e.currentTarget.querySelectorAll<HTMLElement>("[data-kbc-theme-family]"));
    const next = rovingIndex(e.key, rows.indexOf(e.target as HTMLElement), rows.length);
    if (next === null) return;
    e.preventDefault();
    rows[next]?.focus();
  };
  const stop = rovingStop(families, staged, null);

  const stagedFamily = KBC_THEME_FAMILIES.find((f) => f.family === staged);
  const builtin = host?.builtinFamily != null && staged === host.builtinFamily;
  const stagedEntry = builtin || !stagedFamily ? undefined : (lookOf(stagedFamily, kind) ?? stagedFamily.members[0]);
  const standIn = KBC_THEME_FAMILIES.find((f) => f.family === (host?.builtinFamily ?? DEFAULT_FAMILY))?.familyName ?? "the default";
  const note = oneLookNote(stagedFamily, kind, staged === committed, standIn);

  return (
    <div
      className={`kbc-themepicker${asSheet ? " kbc-themepicker--sheet" : ""}${
        inline ? " kbc-themepicker--inline" : ""
      }`}
      data-kbc-themepicker
      role={inline ? "group" : "dialog"}
      aria-modal={asSheet ? true : undefined}
      aria-label="theme"
    >
      <div className="kbc-themepicker__head">
        <span className="kbc-themepicker__title">Theme</span>
        {!inline && (
          <button
            type="button"
            className="kbc-iconbtn kbc-themepicker__close"
            onClick={() => {
              controller.revert();
              close();
            }}
            aria-label="close theme picker"
          >
            <Icon.X width={12} height={12} />
          </button>
        )}
      </div>

      <div className="kbc-themepicker__seg" role="group" aria-label="appearance">
        {APPEARANCES.map(({ value, label, Glyph }) => (
          <button
            key={value}
            type="button"
            className="kbc-themepicker__segbtn"
            data-kbc-theme-appearance={value}
            aria-pressed={appearance === value}
            onClick={() => chooseAppearance(value)}
          >
            <Glyph />
            {label}
          </button>
        ))}
      </div>

      <input
        type="search"
        className="kbc-themepicker__search"
        data-kbc-theme-search
        aria-label="find a theme"
        placeholder="Find a theme"
        autoComplete="off"
        spellCheck={false}
        // A sheet stands on a phone, where the focus would bring up the keyboard over the list.
        autoFocus={!inline && !asSheet}
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        onKeyDown={
          inline
            ? (e) => {
                if (e.key !== "ArrowDown") return;
                e.preventDefault();
                listRef.current?.querySelector<HTMLElement>("[data-kbc-theme-family]")?.focus();
              }
            : undefined
        }
        {...(inline
          ? {}
          : {
              role: "combobox",
              "aria-expanded": true,
              "aria-controls": `${baseId}-list`,
              "aria-autocomplete": "list" as const,
              "aria-activedescendant": families.includes(staged) ? rowId(staged) : undefined,
            })}
      />

      {/* A list box holds options or groups of options, and nothing else: another element between them breaks it for a
          screen reader. */}
      <div
        ref={listRef}
        id={`${baseId}-list`}
        className="kbc-themepicker__list"
        role="listbox"
        aria-label="theme family"
        onKeyDown={inline ? onInlineListKeyDown : undefined}
        onMouseLeave={inline ? endInlinePreview : endHover}
        onBlur={
          inline
            ? (e) => {
                if (!e.currentTarget.contains(e.relatedTarget)) endInlinePreview();
              }
            : undefined
        }
      >
        {groups.map((g) => (
          <div key={g.label} role="group" aria-label={g.label}>
            <div className="kbc-themepicker__group" role="presentation">
              {g.label}
            </div>
            {g.rows.map((f) => {
              const on = staged === f.family;
              const own = lookOf(f, kind);
              return (
                <button
                  key={f.family}
                  id={rowId(f.family)}
                  type="button"
                  className="kbc-themepicker__row"
                  data-kbc-theme-family={f.family}
                  role="option"
                  aria-selected={on}
                  tabIndex={f.family === stop ? 0 : -1}
                  // The move, not the entry: the list scrolling under a still pointer previews nothing.
                  onMouseMove={() => {
                    if (hover.current?.family === f.family) return;
                    // The row under the pointer is the one meant, so a row it only crossed is dropped first.
                    endHover();
                    if (staged === f.family) return;
                    hover.current = { family: f.family, timer: setTimeout(() => stage(f.family), HOVER_MS) };
                  }}
                  onFocus={() => stage(f.family)}
                  onClick={() => {
                    stage(f.family);
                    commit(f.family);
                    close();
                  }}
                >
                  <Sample look={own ?? f.members[0]} />
                  <span className="kbc-themepicker__name">{f.familyName}</span>
                  {!own && <span className="kbc-themepicker__variants">{f.members[0].appearance} only</span>}
                  {on && (
                    <span className="kbc-themepicker__check">
                      <Icon.Check />
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        ))}
      </div>
      {families.length === 0 && (
        <p className="kbc-themepicker__none" role="status">
          No theme with this name.
        </p>
      )}

      {/* The receipt. A DERIVED value is never presented as an authored one:
          `repaired` is how many roles the AA pass had to move off the
          vendor's own hex to clear 4.5:1, and it is stated, not hidden. */}
      <p className="kbc-themepicker__receipt">
        {stagedEntry ? (
          <>
            <strong>{stagedEntry.name}</strong> · {stagedEntry.license}
            {stagedEntry.repaired > 0
              ? ` · ${stagedEntry.repaired} role${stagedEntry.repaired === 1 ? "" : "s"} nudged for AA`
              : " · passes AA as authored"}
          </>
        ) : (
          (builtinReceipt ?? null)
        )}
        {note && <span className="kbc-themepicker__note">{note}</span>}
        {failed === staged && (
          <span className="kbc-themepicker__note" role="alert">
            This theme could not be loaded, so the page keeps its colours.
          </span>
        )}
      </p>

      {sample}

      {extras?.({ staged, appearance })}

      {!inline && <p className="kbc-themepicker__hint">↑↓ preview · Enter apply · Esc revert</p>}
    </div>
  );
}

/// A theme in a few marks: letters on its page, its accent, and some colours of its code.
function Sample({ look }: { look: KbcThemeEntry }) {
  return (
    <span className="kbc-themepicker__sample" style={{ background: look.bg, color: look.ink }} aria-hidden="true">
      Aa
      <i className="kbc-themepicker__accent" style={{ background: look.accent }} />
      {look.code.map((c, i) => (
        <i key={i} style={{ background: c }} />
      ))}
    </span>
  );
}
