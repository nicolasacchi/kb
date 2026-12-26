// The pull requests a terminal's agent opened, with their checks, under its row and on its card of To review.
// `PullsProvider` stands around the page and does the asking once for all rows; a row reads its own session's.

import { createContext, useContext, useMemo, useState, type ReactElement, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { useKbs } from "../../hooks/useKbs";
import { toast } from "../../lib/toast";
import type { HubRow } from "../hub/termHub";
import { canChoose, resultNote } from "../many/manyModel";
import { sendOne } from "../many/manyStore";
import { httpCodeUrls } from "./codeUrls";
import { fetchStandings, fetchTermPulls, noteMergeAsked, pullKey, TERM_PULLS_KEY } from "./pullsApi";
import { mergeOffer, mergeText, pullUrl, pullWords, restedSecs, SHOWN, shownPulls, toAsk, type PullView } from "./pullModel";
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

/** Nothing for a session that opened none. */
export function PullList({ row, now }: { row: HubRow; now: number }): ReactElement | null {
  const all = useContext(Pulls);
  const sid = row.term.session_id;
  const pulls = sid == null ? undefined : all.get(sid);
  if (pulls === undefined) return null;
  const shown = shownPulls(pulls, now);
  if (shown.length === 0) return null;
  const more = shown.length - SHOWN;
  return (
    <ul className="kb-pulls" data-testid="pulls" aria-label={`Pull requests of ${row.title}`}>
      {shown.slice(0, SHOWN).map((p) => (
        <PullItem key={pullKey(p)} pull={p} row={row} now={now} />
      ))}
      {more > 0 ? <li className="kb-pulls__more">{`and ${more} more`}</li> : null}
    </ul>
  );
}

const ASK = { now: "Merge", green: "Merge when green" } as const;

/** One tap tells the agent to merge it; the agent waits for the checks and does it. */
function MergeButton({ pull, row, now }: { pull: PullView; row: HubRow; now: number }): ReactElement | null {
  const confirm = useConfirmOptional();
  const qc = useQueryClient();
  const [busy, setBusy] = useState(false);
  const offer = mergeOffer(pull, restedSecs(row, now));
  const sid = row.term.session_id;
  if (offer === null || sid == null || !canChoose(row)) return null;
  if (offer === "asked") return <span className="kb-pulls__asked">told to merge it</span>;
  const tell = async (): Promise<void> => {
    const text = mergeText(pull);
    const title = `Tell ${row.title} to merge #${pull.number}?`;
    if (confirm === null || !(await confirm({ title, body: text, confirmLabel: "Send", danger: false }))) return;
    setBusy(true);
    try {
      const sent = await sendOne(row, text);
      if (sent.kind !== "sent") {
        toast.err(resultNote(sent));
        return;
      }
      toast.ok(resultNote(sent));
      await noteMergeAsked(sid, pull);
      await qc.invalidateQueries({ queryKey: TERM_PULLS_KEY });
    } catch (e) {
      toast.err(`No message will say when it is merged: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <button
      type="button"
      className="kb-pulls__btn"
      data-testid="pull-merge"
      aria-label={`${ASK[offer]}: #${pull.number}`}
      disabled={busy}
      onClick={() => void tell()}
    >
      {ASK[offer]}
    </button>
  );
}

function PullItem({ pull, row, now }: { pull: PullView; row: HubRow; now: number }): ReactElement {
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
      <MergeButton pull={pull} row={row} now={now} />
    </li>
  );
}
