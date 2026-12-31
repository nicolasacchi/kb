// THEMES - the colours of the looks that are not in themes.gen.css.
//
// kb's own looks are in the stylesheet every page loads. An imported family (`ThemeRef.pack`) is a small module of its
// own: it is loaded when it is chosen, written into the page as the same kind of rule the stylesheet holds, and kept in
// this browser. So the next start has it before the first paint, with no request, and a page that wears one of kb's own
// looks loads none of it.
//
// Loading and keeping are in `looksLoad.ts`, so that a page that needs neither has only the question.
//
// A look is never put on <html> before its rule is there: `lookReady` is the question, `loadLook` the way to a yes.
import { LOOKS_STAMP, THEME_INDEX, type ThemeRef } from "./index.gen";

/// The families kept in this browser, the one used last first: `[family, stamp, { look id: declarations }]`.
export const KEPT_KEY = "kb:looks";

export type Looks = Readonly<Record<string, string>>;
export type Kept = readonly [family: string, stamp: string, looks: Looks];

export const written = new Map<string, string>();
const restored = new Set<string>();
/// Families worn as an earlier build kept them, until their module is here.
export const stale = new Set<string>();

export const themeRef = (id: string | null): ThemeRef | undefined => (id === null ? undefined : THEME_INDEX.find((t) => t.id === id));

/// `--name:value;…`, and nothing that could leave the rule it is written into. What storage holds is checked with it.
function isDeclarations(css: unknown): css is string {
  return typeof css === "string" && css !== "" && css.split(";").every((d) => /^--[\w-]+:[\w #%(),./-]+$/.test(d));
}

/// What this browser kept of `family`, or null: nothing, a store that is blocked, or something that is not colours.
function keptOf(family: string): Kept | null {
  try {
    const all = JSON.parse(window.localStorage.getItem(KEPT_KEY)!) as Kept[];
    const mine = all.find((e) => e[0] === family)!;
    return Object.entries(mine[2]).every(([id, css]) => themeRef(id)?.family === family && isDeclarations(css)) ? mine : null;
  } catch {
    return null;
  }
}

/// Write a family's rules into the page. True when that changed a colour.
export function write(family: string, looks: Looks): boolean {
  const before = Object.keys(looks).map((id) => written.get(id)).join();
  for (const [id, css] of Object.entries(looks)) written.set(id, css);
  if (before === Object.values(looks).join()) return false;
  let style = document.querySelector<HTMLStyleElement>(`style[data-kb-look="${family}"]`);
  if (!style) {
    style = document.createElement("style");
    style.setAttribute("data-kb-look", family);
    document.head.appendChild(style);
  }
  // The selectors of themes.gen.css, for the reasons it gives.
  style.textContent = Object.entries(looks)
    .map(([id, css]) => `.kbc-scope[data-kbc-theme="${id}"],html:root[data-kbc-theme="${id}"]{${css}}`)
    .join("\n");
  return true;
}

/// False when it could not be loaded, this file or the family's; the next call tries again.
const fetchLook = (family: string): Promise<boolean> =>
  import("./looksLoad").then(
    (m) => m.load(family),
    () => false,
  );

/// Can `id` be put on an element now? A look kept in this browser is written into the page by asking.
export function lookReady(id: string): boolean {
  const ref = themeRef(id);
  if (!ref) return false;
  if (!ref.pack || written.has(id)) return true;
  if (typeof window === "undefined" || restored.has(ref.family)) return false;
  restored.add(ref.family);
  const kept = keptOf(ref.family);
  if (!kept) return false;
  write(ref.family, kept[2]);
  if (kept[1] !== LOOKS_STAMP) {
    stale.add(ref.family);
    void fetchLook(ref.family).then((ok) => {
      if (ok) keepLook(id);
    });
  }
  return written.has(id);
}

/// Load the look `id`, with the other one of its family. True when it can be worn.
export async function loadLook(id: string): Promise<boolean> {
  const ref = themeRef(id);
  if (!ref) return false;
  return lookReady(id) || ((await fetchLook(ref.family)) && written.has(id));
}

/// Remember the family of `id` for the next start of a page in this browser.
export function keepLook(id: string): void {
  if (themeRef(id)?.pack) void import("./looksLoad").then((m) => m.keep(id)).catch(() => undefined);
}

/// Test seam: a page that has just been opened.
export function forgetLooksForTest(): void {
  written.clear();
  restored.clear();
  stale.clear();
  for (const s of document.querySelectorAll("style[data-kb-look]")) s.remove();
}
