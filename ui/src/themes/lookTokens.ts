import { written } from "./looks";

/// The custom properties of a loaded look, for what is drawn without CSS (a terminal). Null for one of kb's own.
export function lookTokens(id: string): Readonly<Record<string, string>> | null {
  const css = written.get(id);
  if (css === undefined) return null;
  return Object.fromEntries(css.split(";").map((d) => [d.slice(0, d.indexOf(":")), d.slice(d.indexOf(":") + 1)]));
}
