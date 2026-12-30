import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { fetchHistory } from "../../api/history";
import { useIdentity } from "../../hooks/useArtifactHost";
import { useSavedQueries } from "../../hooks/useSavedQueries";
import EmptyState from "../EmptyState";

export const LAST_SEARCHES = 5;
const READ = 40;

/** The newest `n` different searches; the same words again count once. */
export function lastSearches(queries: readonly (string | null)[], n: number): string[] {
  const out = new Map<string, string>();
  for (const q of queries) {
    const words = q?.trim() ?? "";
    if (words !== "" && !out.has(words.toLowerCase())) out.set(words.toLowerCase(), words);
  }
  return [...out.values()].slice(0, n);
}

// The page Search before anything is asked: the person's own last searches (the ones a result was opened from), then
// the saved ones. They are links, each with its whole address.
export default function SearchStart({ kb }: { kb: string | undefined }) {
  // The route answers with everybody's rows unless it is told whose.
  const me = useIdentity()?.user;
  const recent = useQuery({
    queryKey: ["search-recent", kb ?? "", me ?? ""] as const,
    enabled: kb !== undefined && me !== undefined,
    staleTime: 0,
    queryFn: ({ signal }) => fetchHistory(kb ?? "", { kind: "search", user: me, limit: READ, signal }),
  });
  const last = lastSearches((recent.data ?? []).map((e) => e.query), LAST_SEARCHES);
  const saved = useSavedQueries().queries.filter((s) => s.path === "/search");
  const again = (q: string) => `/search?${new URLSearchParams({ ...(kb ? { kb } : {}), q }).toString()}`;
  if (last.length === 0 && saved.length === 0) {
    return kb !== undefined && recent.isPending ? null : (
      <EmptyState
        icon={<Icon.Search />}
        title="What are you looking for?"
        hint="A few words are enough: documents, conversations, memories and boards are all searched. Or paste a link."
      />
    );
  }
  return (
    <div className="kb-search__start">
      {last.length > 0 && (
        <nav className="kb-search-group" aria-label="Your last searches">
          <h2 className="kb-search-group__name">Your last searches</h2>
          {last.map((q) => (
            <Link key={q} className="kb-lib__pick" to={again(q)}>
              {q}
            </Link>
          ))}
        </nav>
      )}
      {saved.length > 0 && (
        <nav className="kb-search-group" aria-label="Saved searches">
          <h2 className="kb-search-group__name">Saved searches</h2>
          {saved.map((s) => (
            <Link key={s.name} className="kb-lib__pick" to={`${s.path}${s.search}`}>
              {s.name}
            </Link>
          ))}
        </nav>
      )}
    </div>
  );
}
