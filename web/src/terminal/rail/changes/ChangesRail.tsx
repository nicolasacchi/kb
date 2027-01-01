// RAILCHANGES — the Changes tab of the terminal's right panel: the bound
// session's files (grouped by directory), commits and checks, read from the
// existing session card / detail hooks. Derived and honest: freshness is "as of
// the last capture", never live; invalidation rides the existing sessions SSE
// bridge (no timer here fetches). All text is rendered as text nodes. Doors to
// kb-code exist only when the kb carries a `code_url`. No xterm import.
//
// Where the project has other copies (git worktrees), `PlaceBar` stands on top: which one is shown, and what git says
// there. Another copy than the terminal's own shows its files from git, and nothing of the session.

import { useEffect, useMemo, useState, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { StateCard } from "@kb/ui/StateCard";
import { artifactHref } from "../../../lib/artifactHref";
import { httpCodeUrl } from "../../../lib/codeDoors";
import { SESSION_CARD_KEY, useSessionCard } from "../../../hooks/useSessionCard";
import { useCodeLane } from "../../../hooks/useCodeLane";
import { useCodeUrlForKb } from "../../../hooks/useCodeUrlForKb";
import { useSessionDetail } from "../../../hooks/useSessions";
import { PresumedCaption } from "../../BindingChip";
import { otherCopies, placeName, useChosenCopy, useCopies } from "../../changesview/copies";
import { useFileOpen } from "../../files/fileOpen";
import { useFolderFile } from "../../files/folderFile";
import { useRunning } from "../../files/useRunning";
import { pathIn } from "../../review/toSeeModel";
import { useTermRail } from "../context";
import { ChecksLazy } from "./ChecksLazy";
import { OwnCodeDoor } from "./CodeDoor";
import { DiffBody } from "./DiffBody";
import { PlaceBar } from "./PlaceBar";
import {
  LIVE_CAPTURE_HINT,
  NOT_CAPTURED_REASON,
  capCommits,
  commitDoor,
  fileDoor,
  freshnessText,
  groupFiles,
  matchCodeItem,
  readCount,
  sessionPageHref,
  shortSha,
  tierFor,
} from "./changesModel";
import { WrittenHere } from "./WrittenHere";
import "./changesRail.css";

const NONE: ReadonlySet<string> = new Set();

function PageDoor({ sid }: { sid: string }): ReactElement {
  return (
    <a
      className="kb-chgrail__btn"
      data-testid="changes-page-door"
      href={sessionPageHref(sid)}
      target="_blank"
      rel="noreferrer"
    >
      Open in session page
    </a>
  );
}

export function ChangesRail(): ReactElement {
  const { presumed, termId, openReview } = useTermRail();
  const q = useCopies(termId);
  const chosen = useChosenCopy(termId);
  const places = chosen !== null || otherCopies(q.data).length > 0;
  // It reads the folder, not the session, so it is there in every state of this tab.
  const all =
    openReview === undefined ? null : (
      <button
        type="button"
        className="kb-chgrail__btn"
        data-testid="changes-review-all"
        title={`Look through every changed file in ${chosen === null ? "this terminal's folder" : placeName(chosen)}, and comment on it`}
        onClick={() => (chosen === null ? openReview(termId) : openReview(termId, chosen.id))}
      >
        Review all
      </button>
    );
  return (
    <div className="kb-chgrail" data-testid="changes-rail">
      {places ? (
        <PlaceBar termId={termId} copies={q.data} chosen={chosen} onRefresh={() => void q.refetch()}>
          {all}
        </PlaceBar>
      ) : (
        <>
          {q.isError ? (
            <p className="kb-chgrail__hint" data-testid="changes-copies-unknown">
              Whether this project has other copies is not known now.
            </p>
          ) : null}
          {all}
          <OwnCodeDoor termId={termId} copies={q.data} />
        </>
      )}
      {chosen !== null ? null : (
        <>
          {/* What follows is another source: not the folder as it is, but what the session saved. */}
          {places ? <h3 className="kb-panel__title">Saved from this session</h3> : null}
          {presumed ? <PresumedCaption className="kb-chgrail__hint" /> : null}
          <SessionChanges key={termId} />
        </>
      )}
    </div>
  );
}

function SessionChanges(): ReactElement {
  const { sid, termId, cwd } = useTermRail();
  const { running } = useRunning(termId);
  const qc = useQueryClient();
  const { card, loading, error } = useSessionCard(sid ?? "");
  const pending = !!card?.capture_pending;
  // Hold the detail bundle off until the card says the session is captured (a
  // live-only session would only 404); the bridge's session.captured handler
  // refetches both keys.
  const { detail, files, commits, loading: detailLoading } = useSessionDetail(card && !pending ? (sid ?? null) : null);
  const codeUrl = httpCodeUrl(useCodeUrlForKb(detail?.kb || undefined));
  const lane = useCodeLane(codeUrl, sid ?? "");
  const laneItems = lane.data?.commits.available ? lane.data.commits.items : undefined;
  const [showReads, setShowReads] = useState(false);
  const [showAllCommits, setShowAllCommits] = useState(false);
  // CHGDIFF: the one expanded edited row (its row key), or none.
  const [openRow, setOpenRow] = useState<string | null>(null);
  const [now, setNow] = useState<number>(() => Date.now());

  // A local re-render tick for the freshness caption: a timer, never a fetch.
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(t);
  }, []);

  const groups = useMemo(() => groupFiles(files, showReads), [files, showReads]);
  const reads = useMemo(() => readCount(files), [files]);
  const edited = useMemo(() => groupFiles(files, false).flatMap((g) => g.rows), [files]);
  /** Below the terminal's folder: what can be opened from it. */
  const here = useMemo(() => new Map(edited.flatMap((r) => (cwd === undefined ? [] : [[r.path, pathIn(cwd, r.path)] as const].filter((x): x is readonly [string, string] => x[1] !== null)))), [edited, cwd]);
  const listed = useMemo(() => new Set(here.values()), [here]);
  const opener = useFileOpen();
  const fileOf = useFolderFile(running && here.size > 0);
  const openHere = (path: string): void => {
    const all = edited.flatMap((r) => {
      const at = here.get(r.path);
      return at === undefined ? [] : [fileOf(at, { name: r.basename, bytes: null })];
    });
    const one = all.find((f) => f.href === fileOf(path, { name: path, bytes: null }).href);
    if (one !== undefined) opener.open(one, all);
  };

  if (!sid) {
    return (
      <WrittenHere
        key="alone"
        listed={NONE}
        alone
        fallback={
          <StateCard
            kind="empty"
            size="inline"
            title="No session linked yet"
            reason="A session appears here once the harness reports in for this terminal."
          />
        }
      />
    );
  }
  if (loading || (!pending && detailLoading)) {
    return (
      <>
        <StateCard kind="loading" size="inline" title="Loading changes" />
      </>
    );
  }
  if (error || !card) {
    return (
      <>
        <StateCard
          kind="degraded"
          size="inline"
          title="Could not load the changes"
          actions={[
            {
              label: "Retry",
              key: "retry",
              onClick: () => {
                void qc.invalidateQueries({ queryKey: SESSION_CARD_KEY(sid) });
                void qc.invalidateQueries({ queryKey: ["session", sid] });
              },
            },
          ]}
        />
      </>
    );
  }
  if (pending) {
    return (
      <>
        <StateCard kind="empty" size="inline" title="Not captured yet" reason={NOT_CAPTURED_REASON} />
        <WrittenHere listed={NONE} />
      </>
    );
  }

  const hasEvidence = !!detail?.evidence;
  if (edited.length === 0 && reads === 0 && commits.length === 0 && !hasEvidence) {
    return (
      <>
        <StateCard kind="empty" size="inline" title="No changes recorded" />
        <WrittenHere listed={NONE} />
      </>
    );
  }

  const shownCommits = capCommits(commits, showAllCommits);

  return (
    <>
      <>
        <div className="kb-chgrail__bar">
          <p className="kb-chgrail__fresh" data-testid="changes-fresh">
            {freshnessText(detail?.ended_at, now)}
          </p>
          <p className="kb-chgrail__hint">{LIVE_CAPTURE_HINT}</p>
        </div>

        <section className="kb-chgrail__section" data-testid="changes-files">
          <div className="kb-chgrail__head">
            <h3 className="kb-panel__title">Files</h3>
            <PageDoor sid={sid} />
          </div>
          {groups.length === 0 ? (
            <p className="kb-chgrail__hint">No files edited.</p>
          ) : (
            groups.map((g, gi) => (
              <div key={g.dir} className="kb-chgrail__dir" data-testid="changes-dir" data-dir={g.dir}>
                <p className="kb-chgrail__dirname" title={g.dir}>
                  {g.dir} <span className="kb-chgrail__count">{g.rows.length}</span>
                </p>
                <ul className="kb-chgrail__list" role="list">
                  {g.rows.map((r, ri) => {
                    const rowKey = `${r.path}:${r.action}:${r.viaSubagent}`;
                    const diffId = `kb-chgdiff-${gi}-${ri}`;
                    const open = r.edited && openRow === rowKey;
                    const door = fileDoor(codeUrl, r.path);
                    const path = running ? here.get(r.path) : undefined;
                    const inCorpus = r.inCorpus && r.kb && r.sourceRelative ? artifactHref(r.kb, r.sourceRelative) : null;
                    return (
                      <li key={rowKey} className="kb-chgrail__file" data-testid="changes-file" data-action={r.action}>
                        {r.edited ? (
                          <button
                            type="button"
                            className="kb-chgrail__name kb-chgrail__name--toggle"
                            data-testid="changes-diff-toggle"
                            title={r.path}
                            aria-expanded={open}
                            aria-controls={diffId}
                            onClick={() => setOpenRow(open ? null : rowKey)}
                          >
                            <Icon.Chevron aria-hidden className={open ? "kb-chgrail__chev kb-chgrail__chev--open" : "kb-chgrail__chev"} />
                            {r.basename}
                          </button>
                        ) : (
                          <span className="kb-chgrail__name" title={r.path}>
                            {r.basename}
                          </span>
                        )}
                        <span className="kb-chgrail__chip">{r.action}</span>
                        {r.viaSubagent ? (
                          <span className="kb-chgrail__chip" data-testid="changes-subagent">
                            via subagent
                          </span>
                        ) : null}
                        {door ? (
                          <a className="kb-chgrail__door" data-testid="changes-file-door" href={door} target="_blank" rel="noreferrer">
                            kb-code
                          </a>
                        ) : null}
                        {path !== undefined ? (
                          <button
                            type="button"
                            className="kb-chgrail__door kb-chgrail__open"
                            data-testid="changes-file-open"
                            data-file={fileOf(path, { name: r.basename, bytes: null }).href}
                            aria-label={`Open ${r.basename}`}
                            onClick={() => openHere(path)}
                          >
                            Open
                          </button>
                        ) : null}
                        {inCorpus ? (
                          <a className="kb-chgrail__door" data-testid="changes-file-artifact" href={inCorpus} target="_blank" rel="noreferrer">
                            Open in kb
                          </a>
                        ) : null}
                        {open ? <DiffBody termId={termId} path={r.path} id={diffId} /> : null}
                      </li>
                    );
                  })}
                </ul>
              </div>
            ))
          )}
          {reads > 0 ? (
            <button type="button" className="kb-chgrail__btn" data-testid="changes-toggle-reads" onClick={() => setShowReads((v) => !v)}>
              {showReads ? "Hide read files" : `Show ${reads} read file${reads === 1 ? "" : "s"}`}
            </button>
          ) : null}
        </section>
        <WrittenHere listed={listed} />
        {opener.layer}

        <section className="kb-chgrail__section" data-testid="changes-commits">
          <div className="kb-chgrail__head">
            <h3 className="kb-panel__title">Commits</h3>
            <PageDoor sid={sid} />
          </div>
          {commits.length === 0 ? (
            <p className="kb-chgrail__hint">No commits recorded.</p>
          ) : (
            <ul className="kb-chgrail__list" role="list">
              {shownCommits.map((c, i) => {
                const item = matchCodeItem(c.sha, laneItems);
                const tier = tierFor(item);
                const door = commitDoor(codeUrl, item);
                const sha = shortSha(c);
                return (
                  <li key={`${c.sha ?? ""}:${i}`} className="kb-chgrail__commit" data-testid="changes-commit">
                    <span className="kb-chgrail__subject">{c.subject ?? ""}</span>
                    <span className="kb-chgrail__meta">
                      <span className="kb-chgrail__chip">{c.kind}</span>
                      {sha ? <code className="kb-chgrail__sha">{sha}</code> : null}
                      {c.resolved === false ? (
                        <span className="kb-chgrail__chip kb-chgrail__chip--warn" data-testid="changes-unresolved">
                          unresolved
                        </span>
                      ) : null}
                      {tier ? (
                        <span className="kb-chgrail__chip" data-testid="changes-tier" data-tier={tier}>
                          {tier}
                        </span>
                      ) : null}
                      {door ? (
                        <a className="kb-chgrail__door" data-testid="changes-commit-door" href={door} target="_blank" rel="noreferrer">
                          kb-code
                        </a>
                      ) : null}
                    </span>
                  </li>
                );
              })}
            </ul>
          )}
          {!showAllCommits && commits.length > shownCommits.length ? (
            <button type="button" className="kb-chgrail__btn" data-testid="changes-show-all" onClick={() => setShowAllCommits(true)}>
              {`Show all ${commits.length}`}
            </button>
          ) : null}
        </section>

        <div className="kb-chgrail__checks" data-testid="changes-checks">
          {detail ? <ChecksLazy detail={detail} /> : null}
          <PageDoor sid={sid} />
        </div>
      </>
    </>
  );
}
