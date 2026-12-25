// The pull requests a terminal's agent opened, with their checks, under its row and on its card of To review.
// `PullsProvider` stands around the page and does the asking once for all rows; a row reads its own session's.

import { createContext, useContext, useMemo, type ReactElement, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { useKbs } from "../../hooks/useKbs";
import { httpCodeUrls } from "./codeUrls";
import { fetchStandings, fetchTermPulls, pullKey, TERM_PULLS_KEY } from "./pullsApi";
import { pullUrl, pullWords, SHOWN, shownPulls, toAsk, type PullView } from "./pullModel";
import "./pulls.css";

/** While checks run. kb-code asks GitHub no oftener than this. */
const RUNNING_MS = 30_000;
const SETTLED_MS = 60_000;

type BySession = ReadonlyMap<string, readonly PullView[]>;
const NONE: BySession = new Map();
const Pulls = createContext<BySession>(NONE);

export function PullsProvider({ children }: { children: ReactNode }): ReactElement {
  const opened = useQuery({
    queryKey: TERM_PULLS_KEY,
    queryFn: ({ signal }) => fetchTermPulls(signal),
    staleTime: SETTLED_MS,
    // A daemon that does not know the route yet answers 404, and will again.
    retry: false,
  });
  const asked = useMemo(() => toAsk(opened.data), [opened.data]);
  const { data: kbs } = useKbs({ enabled: asked.length > 0 });
  const codeUrls = useMemo(() => httpCodeUrls(kbs), [kbs]);
  const standings = useQuery({
    queryKey: ["term", "pull-standings", codeUrls.join(" "), asked.map(pullKey).join(",")],
    queryFn: ({ signal }) => fetchStandings(codeUrls, asked, signal),
    enabled: asked.length > 0 && codeUrls.length > 0,
    staleTime: RUNNING_MS,
    retry: false,
    // Another list is another key: what is known of the old one stays until the new one is there.
    placeholderData: (before) => before,
    // Only while the page is in sight (TanStack's default for an interval).
    refetchInterval: ({ state }) =>
      [...(state.data?.values() ?? [])].some((s) => (s.checks?.running ?? 0) > 0) ? RUNNING_MS : SETTLED_MS,
    refetchOnWindowFocus: true,
  });
  const known = standings.data;
  const value = useMemo<BySession>(
    () =>
      new Map(
        (opened.data?.sessions ?? []).map((s) => [
          s.session,
          s.pulls.map((p) => ({ ...p, standing: known?.get(pullKey(p)) ?? null })),
        ]),
      ),
    [opened.data, known],
  );
  return <Pulls.Provider value={value}>{children}</Pulls.Provider>;
}

/** Nothing for a session that opened none. `name`: whose they are, for a screen reader. */
export function PullList({ sid, name, now }: { sid: string | null | undefined; name: string; now: number }): ReactElement | null {
  const all = useContext(Pulls);
  const pulls = sid == null ? undefined : all.get(sid);
  if (pulls === undefined) return null;
  const shown = shownPulls(pulls, now);
  if (shown.length === 0) return null;
  const more = shown.length - SHOWN;
  return (
    <ul className="kb-pulls" data-testid="pulls" aria-label={`Pull requests of ${name}`}>
      {shown.slice(0, SHOWN).map((p) => (
        <PullItem key={pullKey(p)} pull={p} />
      ))}
      {more > 0 ? <li className="kb-pulls__more">{`and ${more} more`}</li> : null}
    </ul>
  );
}

function PullItem({ pull }: { pull: PullView }): ReactElement {
  const { standing } = pull;
  const said = standing === null ? null : pullWords(standing);
  const failed = standing?.checks?.failed_names ?? [];
  const title = failed.length > 0 ? `Failed: ${failed.join(", ")}` : `Open ${pull.repo}#${pull.number} on GitHub`;
  return (
    <li className="kb-pulls__item">
      <a
        className="kb-pulls__link"
        href={pullUrl(pull)}
        target="_blank"
        rel="noopener noreferrer"
        title={title}
        data-testid="pull"
        data-tone={said?.tone ?? "quiet"}
      >
        <Icon.PullRequest className="kb-pulls__icon" width={14} height={14} aria-hidden="true" />
        <span className="kb-pulls__number">{`#${pull.number}`}</span>
        {standing !== null ? (
          <span className="kb-pulls__title" dir="auto">
            {standing.title}
          </span>
        ) : null}
        {said !== null ? <span className="kb-pulls__words">{said.words}</span> : null}
      </a>
    </li>
  );
}
