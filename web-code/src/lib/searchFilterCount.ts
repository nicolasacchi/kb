// PH2-CFIND - the number drawn on the phone Search page's Filter button: how many kbcq/1 narrowing clauses
// the query box currently holds. Derived by PARSING the query (never by counting substrings), so it can
// only ever name a clause that is in force and visible in the box. `group:` is not counted (it has its own
// visible chip) and neither is `explain:` (a diagnostic, not a narrowing).

import { parse } from "./kbcq";

export function searchFilterCount(q: string): number {
  const p = parse(q);
  const f = p.filters;
  const singles: (string | boolean | null)[] = [
    f.lang,
    f.path,
    f.repo,
    f.case,
    f.model,
    f.controller,
    f.action,
    f.route,
    f.job,
    f.rails,
    f.branch,
    f.touches,
    f.by,
    f.agent,
    p.sort,
  ];
  let n = singles.filter((v) => v !== null).length;
  n += f.ext.length + f.kind.length;
  n += f.not_lang.length + f.not_path.length + f.not_ext.length + f.not_kind.length;
  if (p.facets) n += 1;
  return n;
}
