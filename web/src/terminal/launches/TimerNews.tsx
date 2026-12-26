// On the Terminals page: a saved launch that did not start at its time, or whose
// first prompt did not go. Nobody was there to see it. It stays until it is read,
// on every device, or until the next run goes well.

import { useState, type ReactElement } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { FROM_HUB_STATE } from "../hub/termHub";
import { runTerm, runWords, unreadRuns } from "./timer";
import { useLaunchActions, useTermLaunches, writeRefusal } from "./useLaunches";
import "./launches.css";

export function TimerNews({ now }: { now: number }): ReactElement | null {
  const { items } = useTermLaunches();
  const acts = useLaunchActions();
  const [refusal, setRefusal] = useState<string | null>(null);
  const news = unreadRuns(items).map((l) => ({ ...l, opens: runTerm(l.last) }));
  if (news.length === 0) return null;
  const read = async (id: string): Promise<void> => {
    setRefusal(null);
    try {
      await acts.patch(id, { seen: true });
    } catch (e) {
      setRefusal(writeRefusal(e));
    }
  };
  return (
    <section className="kb-timernews" aria-label="Timed launches that went wrong" data-testid="timer-news">
      <ul>
        {news.map((l) => (
          <li key={l.id} data-testid="timer-news-row" data-outcome={l.last.outcome}>
            <Icon.Warn aria-hidden="true" width={16} height={16} />
            <span className="kb-timernews__text">
              <strong>
                <bdi>{l.name}</bdi>
              </strong>{" "}
              {runWords(l.last, now, true)}
            </span>
            <span className="kb-timernews__acts">
              {l.opens !== undefined && (
                <Link
                  className="kb-timernews__btn"
                  to={`/terminals/${encodeURIComponent(l.opens)}`}
                  state={FROM_HUB_STATE}
                  data-testid="timer-news-open"
                >
                  Open
                </Link>
              )}
              <button
                type="button"
                className="kb-timernews__btn"
                aria-label={`Dismiss the message about ${l.name}`}
                data-testid="timer-news-read"
                onClick={() => void read(l.id)}
              >
                Dismiss
              </button>
            </span>
          </li>
        ))}
      </ul>
      {refusal !== null && <p role="alert">{refusal}</p>}
    </section>
  );
}
