// SEARCH - a line a search found, with the text it holds marked. A text node: markup in it is text.

import type { ReactElement } from "react";

/**
 * Where `line` first holds `text`, compared as the host does (character by character, upper and lower case
 * alike), or null. A character can be longer in lower case, so every place in the lower-case line keeps the
 * place of its character.
 */
export function matchIn(line: string, text: string): readonly [number, number] | null {
  const places: number[] = [];
  let lower = "";
  let at = 0;
  for (const c of line) {
    const l = c.toLowerCase();
    for (let i = 0; i < l.length; i += 1) places.push(at);
    lower += l;
    at += c.length;
  }
  places.push(at);
  const needle = Array.from(text, (c) => c.toLowerCase()).join("");
  const from = lower.indexOf(needle);
  if (from === -1) return null;
  let to = from + needle.length;
  // The match ends with a whole character.
  while (to < lower.length && places[to] === places[to - 1]) to += 1;
  return [places[from], places[to]];
}

/** `at`: the match, or null for a line the page cannot place it in, which is shown as it came. */
export function MatchedLine({ line, at }: { line: string; at: readonly [number, number] | null }): ReactElement {
  const [from, to] = at ?? [0, 0];
  return (
    <span className="kb-hubfind__line">
      {line.slice(0, from)}
      {from === to ? null : <mark className="kb-hubfind__mark">{line.slice(from, to)}</mark>}
      {line.slice(to)}
    </span>
  );
}
