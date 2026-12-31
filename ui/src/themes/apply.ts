// kbc-theme/1 — the DOM half of the theme engine, shared by both SPAs.
//
// `derive.ts` is pure math and `index.gen.ts` / `themes.gen.css` / `looks/` are
// its checked-in output; this module is the one place that turns a (family,
// appearance) choice into the attributes that CSS selects on:
//
//   <html data-theme="dark|light|system">   the APPEARANCE axis (structural
//                                           dark/light bit CM6 and legacy
//                                           CSS key on)
//   <html data-kbc-theme="<theme id>">      the resolved registry theme the
//                                           generated CSS selects on
//   <html style="color-scheme: …">          native widgets follow the choice
//                                           (the CSS roles follow the
//                                           data-theme selectors instead)
//
// Storage is NOT here: each app owns where its preference lives (kb-code's
// `lib/prefs.ts`, kb's `api/prefs.ts`, different keys, different blobs) and
// calls in with plain values. Everything below is idempotent, so re-running
// it from a prefs change, a preview or an OS scheme flip is always safe.
//
// `builtinFamily` is the one host-specific knob. kb-code ships its built-in
// `kbc` palette in its own tokens.css and wants NO `data-kbc-theme` for it
// (a fresh browser's DOM stays byte-identical to before themes existed); kb
// has no hand-written palette any more, so it passes `null` and every family,
// `kb-classic` included, resolves to an attribute.
//
// A look of an imported set is not in the stylesheet (`looks.ts`). It goes on
// <html> once its rule is in the page: at once when this browser kept it, else
// when it has loaded, and meanwhile the page stays as it is.
import { THEME_INDEX } from "./index.gen";
import { keepLook, loadLook, lookReady, themeRef } from "./looks";

/// Fired on `window` after the theme attributes change, and when a look a part of the page waits for came.
export const THEME_APPLIED_EVENT = "kb:theme-applied";

export type ThemeAppearance = "light" | "dark" | "system";

export interface ThemeHostOptions {
  /// A family the host paints from its own CSS: resolving it yields no
  /// `data-kbc-theme`. `null` / omitted = every family is attribute-driven.
  readonly builtinFamily?: string | null;
}

/// Does the OS currently ask for light? Only consulted when the appearance
/// is `system` and the family is attribute-driven.
export function prefersLight(): boolean {
  return typeof window !== "undefined" && typeof window.matchMedia === "function"
    ? window.matchMedia("(prefers-color-scheme: light)").matches
    : false;
}

/// Coerce a stored / missing family to one the registry carries. An unknown
/// id (a downgrade, a hand-edited blob) degrades to `fallback` rather than
/// leaving the app on an attribute nothing styles.
export function coerceFamily(
  family: string | null | undefined,
  fallback: string,
  host: ThemeHostOptions = {},
): string {
  if (!family) return fallback;
  if (host.builtinFamily != null && family === host.builtinFamily) return family;
  return THEME_INDEX.some((t) => t.family === family) ? family : fallback;
}

/// The family that stands in for one without a look for the wanted appearance.
export const DEFAULT_FAMILY = "kb-classic";

/// Resolve (family, appearance) to a `data-kbc-theme` value, or `null` for
/// "leave the attribute off and let the host's own CSS paint". PURE except
/// for the injected `light` flag, so it is unit-testable without a DOM.
/// A family with only a dark or only a light look is not worn against its kind
/// (dark text rules on a light page): the host's own default stands in.
export function resolveThemeId(
  family: string,
  appearance: ThemeAppearance,
  light: boolean,
  host: ThemeHostOptions = {},
): string | null {
  if (host.builtinFamily != null && family === host.builtinFamily) return null;
  const members = THEME_INDEX.filter((t) => t.family === family);
  if (members.length === 0) return null;
  const want = wantedKind(appearance, light);
  return members.find((t) => t.appearance === want)?.id ?? standIn(want, host);
}

const wantedKind = (appearance: ThemeAppearance, light: boolean): "light" | "dark" =>
  appearance === "system" ? (light ? "light" : "dark") : appearance;

const standIn = (want: "light" | "dark", host: ThemeHostOptions): string | null =>
  host.builtinFamily != null ? null : `${DEFAULT_FAMILY}-${want}`;

/// Keep the `theme-color` meta on the theme the user actually chose.
/// `index.html` may key two of these to `prefers-color-scheme`, so picking
/// light on a dark OS would leave the mobile browser chrome dark. We resolve
/// the live `--bg` and collapse them to one unconditional meta.
export function applyThemeColorMeta(): void {
  const bg = getComputedStyle(document.documentElement).getPropertyValue("--bg").trim();
  if (!bg) return;
  const head = document.head;
  if (!head) return;
  const metas = Array.from(head.querySelectorAll('meta[name="theme-color"]'));
  for (const m of metas.slice(1)) m.remove();
  const meta = (metas[0] as HTMLMetaElement | undefined) ?? document.createElement("meta");
  meta.setAttribute("name", "theme-color");
  meta.removeAttribute("media");
  meta.setAttribute("content", bg);
  if (!meta.parentNode) head.appendChild(meta);
}

/// Counts the wishes, so that a look which arrives late never replaces a newer choice.
let turn = 0;

function put(appearance: ThemeAppearance, family: string, id: string | null): void {
  const root = document.documentElement;
  root.setAttribute("data-theme", appearance);
  root.style.colorScheme = appearance === "system" ? "light dark" : appearance;
  if (id) root.setAttribute("data-kbc-theme", id);
  else root.removeAttribute("data-kbc-theme");
  // Another family's look is shown for the chosen one: said, for whoever wants the chosen one's other half.
  if (id && themeRef(id)?.family !== family) root.setAttribute("data-kbc-family", family);
  else root.removeAttribute("data-kbc-family");
  // Every theme change funnels through here, so this is the one place a
  // listener (kb's reader re-sending the colour scheme to the artifact
  // iframe) can hear it without watching the attribute.
  if (typeof window !== "undefined") window.dispatchEvent(new Event(THEME_APPLIED_EVENT));
}

/// Wear the look of (family, appearance), now or when it has loaded, and run `then` after it. `settle`: the appearance
/// holds at once all the same, in the look the page wears if that is of the right kind, else in the stand-in.
export function wear(
  appearance: ThemeAppearance,
  family: string,
  host: ThemeHostOptions,
  settle: boolean,
  then: (id: string | null) => void,
): void {
  const id = resolveThemeId(family, appearance, prefersLight(), host);
  const mine = ++turn;
  const show = (look: string | null): void => {
    put(appearance, family, look);
    then(look);
  };
  if (id === null || lookReady(id)) {
    show(id);
    return;
  }
  if (settle) {
    const want = wantedKind(appearance, prefersLight());
    const worn = document.documentElement.getAttribute("data-kbc-theme");
    show(themeRef(worn)?.appearance === want ? worn : standIn(want, host));
  }
  void loadLook(id).then((ok) => {
    if (ok && mine === turn) show(id);
  });
}

export interface ApplyThemeOptions extends ThemeHostOptions {
  /// The host's own change to the colours a look has just brought (kb-code's contrast), after every look.
  readonly adjust?: () => void;
}

let osSchemeListener: (() => void) | null = null;

/// Full apply: attributes, the host's adjustment, the `theme-color` meta, and (for
/// `system` with an attribute-driven family) an OS-flip listener, because
/// such a family is resolved in JS rather than by a media query. One listener
/// at a time; re-registered on every apply.
export function applyTheme(
  appearance: ThemeAppearance,
  family: string,
  opts: ApplyThemeOptions = {},
): void {
  wear(appearance, family, opts, true, (id) => {
    if (id) keepLook(id);
    opts.adjust?.();
    applyThemeColorMeta();
  });

  const mq =
    typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia("(prefers-color-scheme: light)")
      : null;
  if (mq && osSchemeListener) mq.removeEventListener("change", osSchemeListener);
  osSchemeListener = null;
  const attributeDriven = !(opts.builtinFamily != null && family === opts.builtinFamily);
  if (mq && appearance === "system" && attributeDriven) {
    osSchemeListener = () => applyTheme(appearance, family, opts);
    mq.addEventListener("change", osSchemeListener);
  }
}
