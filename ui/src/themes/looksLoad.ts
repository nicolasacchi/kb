// THEMES - the half of `looks.ts` that only a page with an imported look needs: load a family's colours, and keep them
// in this browser. Itself loaded on demand.
import { THEME_APPLIED_EVENT } from "./apply";
import { LOOKS_STAMP, THEME_INDEX } from "./index.gen";
import { KEPT_KEY, stale, themeRef, write, written, type Kept, type Looks } from "./looks";
import loaders from "./looks/index.gen";

/// The page's family and one for each kind of terminal, and one to spare.
const KEPT_MAX = 4;

/// The family's own colours, from its module. False when it could not be loaded; the next call tries again.
export async function load(family: string): Promise<boolean> {
  let looks: Looks;
  try {
    looks = (await loaders[family]()).default;
  } catch {
    return false;
  }
  const painted = Object.keys(looks).every((id) => written.has(id));
  const changed = write(family, looks);
  stale.delete(family);
  // What an earlier build kept was painted in the meantime, and is not what this one says.
  if (painted && changed) window.dispatchEvent(new Event(THEME_APPLIED_EVENT));
  return true;
}

/// The entries of the store. What one says is checked when it is used (`looks.ts`).
function readKept(): Kept[] {
  try {
    const raw = JSON.parse(window.localStorage.getItem(KEPT_KEY) ?? "null") as unknown;
    return Array.isArray(raw) ? raw.filter((e: unknown): e is Kept => Array.isArray(e)) : [];
  } catch {
    return [];
  }
}

function writeKept(entries: readonly Kept[]): void {
  try {
    window.localStorage.setItem(KEPT_KEY, JSON.stringify(entries.slice(0, KEPT_MAX)));
  } catch {
    // Private mode, or full: the next start loads it again.
  }
}

/// Remember the family of `id` for the next start of a page in this browser.
export function keep(id: string): void {
  const ref = themeRef(id);
  if (!ref?.pack || !written.has(id) || stale.has(ref.family)) return;
  const all = readKept();
  if (all[0]?.[0] === ref.family && all[0][1] === LOOKS_STAMP) return;
  const looks: Record<string, string> = {};
  for (const t of THEME_INDEX) {
    const css = t.family === ref.family ? written.get(t.id) : undefined;
    if (css !== undefined) looks[t.id] = css;
  }
  const mine: Kept = [ref.family, LOOKS_STAMP, looks];
  writeKept([mine, ...all.filter(([family]) => family !== ref.family)]);
}
