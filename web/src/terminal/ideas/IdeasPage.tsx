// /terminals/_ideas: what was proposed for each project and nobody started yet. One press starts it, in a new session
// or in an agent that runs; several chosen ones start side by side, each in a session of its own. What stands in line
// kb starts by itself, one after the other (IdeaLine.tsx).

import { useId, useMemo, useState, type FormEvent, type ReactElement } from "react";
import { Link } from "react-router-dom";
import { StateCard } from "@kb/ui/StateCard";
import { useDocumentTitle } from "../../hooks/useDocumentTitle";
import { useNowTick } from "../../hooks/useNowTick";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { relativeAge } from "../../lib/time";
import { toast } from "../../lib/toast";
import { cwdBasename } from "../binding";
import { buildHubUrl, FROM_HUB_STATE, type HubRow } from "../hub/termHub";
import { useSwitchRows } from "../hub/useSwitchRows";
import { canChoose } from "../many/manyModel";
import { sendText } from "../phone/driveApi";
import { ASK_FOR_IDEAS, MAX_TITLE_CHARS, groupIdeas, isHarness, projectOf, type IdeaGroup } from "./ideas";
import { IdeaLine, Sessions } from "./IdeaLine";
import { addIdea, closeIdea, dropIdea, intoLine, startIdea, type IdeaQueue, type ProjectIdea } from "./ideasApi";
import { useIdeas, why } from "./useIdeas";
import "./ideas.css";

/** The agents an idea can be given to: those that take a message now, of the project first. */
function agentsFor(rows: readonly HubRow[], project: string | null): HubRow[] {
  const usable = rows.filter((r) => canChoose(r) && isHarness(r.term.harness) && r.run !== "needs");
  const near = (r: HubRow): number => (project !== null && projectOf(r.term) === project ? 0 : 1);
  return [...usable].sort((a, b) => near(a) - near(b));
}

function AgentPick({ rows, project, label, testId, disabled, onPick }: { rows: readonly HubRow[]; project: string | null; label: string; testId: string; disabled: boolean; onPick: (term: string) => void }): ReactElement | null {
  const agents = agentsFor(rows, project);
  if (agents.length === 0) return null;
  return (
    <select
      className="kb-ideas__pick"
      data-testid={testId}
      aria-label={label}
      value=""
      disabled={disabled}
      onChange={(e) => {
        if (e.target.value !== "") onPick(e.target.value);
      }}
    >
      <option value="">{label}</option>
      {agents.map((r) => (
        <option key={r.term.id} value={r.term.id}>
          {`${r.title} (${r.project})`}
        </option>
      ))}
    </select>
  );
}

const sessionOf = ({ harness, model }: IdeaQueue): { harness: string; model?: string } => (model === undefined ? { harness } : { harness, model });

interface ItemProps {
  idea: ProjectIdea;
  rows: readonly HubRow[];
  now: number;
  how: IdeaQueue;
  chosen: boolean;
  onChoose: (on: boolean) => void;
}

function Item({ idea, rows, now, how, chosen, onChoose }: ItemProps): ReactElement {
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const { id, title, started } = idea;
  const run = (what: Promise<unknown>, said?: string): void => {
    setBusy(true);
    setFailed(null);
    what
      .then(
        () => {
          if (said !== undefined) toast.ok(said);
        },
        (e: unknown) => setFailed(why(e)),
      )
      .finally(() => setBusy(false));
  };
  const at = started === undefined ? undefined : rows.find((r) => r.term.id === started.term);
  const age = relativeAge(idea.created_unix, now);
  const place = how.ids.indexOf(id) + 1;
  return (
    <li className="kb-ideas__item" data-testid="idea" data-idea={id} data-state={idea.state}>
      <label className="kb-ideas__what">
        <input type="checkbox" data-testid="idea-choose" checked={chosen} disabled={idea.state !== "open"} onChange={(e) => onChoose(e.target.checked)} />
        <span dir="auto">{title}</span>
      </label>
      {idea.body !== undefined ? (
        <details className="kb-ideas__body">
          <summary>More</summary>
          <p dir="auto">{idea.body}</p>
        </details>
      ) : null}
      <p className="kb-ideas__facts">
        {idea.by?.harness !== undefined ? <span>{launchHarnessLabel(idea.by.harness)}</span> : null}
        <span>{age === "" || age === "now" ? "just now" : `${age} ago`}</span>
        {place > 0 ? <span data-testid="idea-place">{`In line: ${place}`}</span> : null}
        {started?.term === "" ? <span>{started.unsent === undefined ? "Starting…" : "Not known in which terminal"}</span> : null}
        {started !== undefined && started.term !== "" ? (
          <Link to={buildHubUrl({ id: started.term })} state={FROM_HUB_STATE} data-testid="idea-term">
            {at !== undefined ? `Started in ${at.title}` : "Started in a terminal that is over"}
          </Link>
        ) : null}
      </p>
      {started?.unsent !== undefined ? (
        <p className="kb-ideas__bad" role="alert">
          {started.unsent}
        </p>
      ) : null}
      {failed !== null ? (
        <p className="kb-ideas__bad" role="alert" data-testid="idea-failed">
          {failed}
        </p>
      ) : null}
      <div className="kb-ideas__acts">
        {idea.state === "open" ? (
          <>
            <button type="button" className="kb-ideas__btn" data-testid="idea-start" disabled={busy || idea.cwd === undefined} title={idea.cwd ?? "kb does not know its folder: give it to an agent"} onClick={() => run(startIdea(id, sessionOf(how)), "Started in a new session")}>
              Start
            </button>
            {place === 0 ? (
              <button type="button" className="kb-ideas__btn" data-testid="idea-line" disabled={busy || idea.cwd === undefined} title="kb starts it by itself when its turn comes" onClick={() => run(intoLine(id))}>
                Put in line
              </button>
            ) : null}
            <AgentPick rows={rows} project={idea.project} label="Give to an agent" testId="idea-give" disabled={busy} onPick={(term) => run(startIdea(id, { term }), "Sent")} />
          </>
        ) : (
          <button type="button" className="kb-ideas__btn" data-testid="idea-reopen" disabled={busy} title="Nobody works on it any more" onClick={() => run(closeIdea(id, false))}>
            Not started
          </button>
        )}
        <button type="button" className="kb-ideas__btn" data-testid="idea-done" disabled={busy} onClick={() => run(closeIdea(id, true))}>
          Done
        </button>
        <button type="button" className="kb-ideas__btn" data-testid="idea-drop" disabled={busy} title="Take it off the list" onClick={() => run(dropIdea(id))}>
          Delete
        </button>
      </div>
    </li>
  );
}

/** Write one down yourself. Its folder is that of a terminal or of another idea of the project. */
function Add({ groups, rows }: { groups: readonly IdeaGroup[]; rows: readonly HubRow[] }): ReactElement {
  const listId = useId();
  const [title, setTitle] = useState("");
  const [project, setProject] = useState("");
  const [failed, setFailed] = useState<string | null>(null);
  const folders = useMemo(() => {
    const out = new Map<string, string>();
    for (const { ideas } of groups) for (const i of ideas) if (i.cwd !== undefined) out.set(i.project, i.cwd);
    for (const { term } of rows) {
      const name = projectOf(term);
      // The repository itself before a working copy of it, which may be gone tomorrow.
      if (name !== null && (!out.has(name) || cwdBasename(term.cwd) === name)) out.set(name, term.cwd);
    }
    return out;
  }, [groups, rows]);
  const name = project.trim();
  const usable = title.trim() !== "" && name !== "" && !name.includes("/");
  const add = (e: FormEvent): void => {
    e.preventDefault();
    if (!usable) return;
    const cwd = folders.get(name);
    setFailed(null);
    addIdea({ project: name, title: title.trim(), ...(cwd !== undefined ? { cwd } : {}) }).then(
      () => setTitle(""),
      (err: unknown) => setFailed(why(err)),
    );
  };
  return (
    <form className="kb-ideas__add" onSubmit={add} data-testid="ideas-add">
      <label>
        <span>An idea of yours</span>
        <input type="text" maxLength={MAX_TITLE_CHARS} data-testid="ideas-add-title" value={title} onChange={(e) => setTitle(e.target.value)} />
      </label>
      <label>
        <span>Project</span>
        <input type="text" list={listId} autoCapitalize="off" autoCorrect="off" spellCheck={false} data-testid="ideas-add-project" value={project} onChange={(e) => setProject(e.target.value)} />
        <datalist id={listId}>
          {[...folders.keys()].map((p) => (
            <option key={p} value={p} />
          ))}
        </datalist>
      </label>
      <button type="submit" className="kb-ideas__btn" data-testid="ideas-add-go" disabled={!usable}>
        Add
      </button>
      {failed !== null ? (
        <p className="kb-ideas__bad" role="alert">
          {failed}
        </p>
      ) : null}
    </form>
  );
}

export function IdeasPage(): ReactElement {
  useDocumentTitle("Ideas");
  const now = useNowTick();
  const rows = useSwitchRows();
  const query = useIdeas();
  const groups = useMemo(() => groupIdeas(query.data?.ideas ?? []), [query.data]);
  const queue = query.data?.queue;
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const all = groups.flatMap((g) => g.ideas);
  // What another device started meanwhile is not started again.
  const chosen = all.filter((i) => picked.has(i.id) && i.state === "open" && i.cwd !== undefined);

  const choose = (id: string, on: boolean): void => {
    const next = new Set(picked);
    if (on) next.add(id);
    else next.delete(id);
    setPicked(next);
  };
  const forChosen = async (what: (id: string) => Promise<unknown>, done: string, all: (n: number) => string): Promise<void> => {
    setBusy(true);
    let n = 0;
    let stopped: string | null = null;
    for (const idea of chosen) {
      try {
        await what(idea.id);
        n += 1;
      } catch (e) {
        // The next one would meet the same: no room for another terminal, a runner that does not answer.
        stopped = why(e);
        break;
      }
    }
    setBusy(false);
    setPicked(new Set());
    if (stopped !== null) toast.err(`${done} ${n} of ${chosen.length}. ${stopped}`);
    else toast.ok(all(n));
  };
  const startChosen = (how: IdeaQueue): Promise<void> =>
    forChosen((id) => startIdea(id, sessionOf(how)), "Started", (n) => (n === 1 ? "Started in a new session" : `Started ${n}, each in a session of its own`));
  const lineUpChosen = (): Promise<void> => forChosen((id) => intoLine(id), "In line:", (n) => (n === 1 ? "Put in line" : `Put ${n} in line`));
  const ask = (term: string): void => {
    const row = rows.find((r) => r.term.id === term);
    if (row === undefined) return;
    const drive = { termId: term, harness: row.term.harness, viewer: null, confirm: async () => false };
    sendText(drive, ASK_FOR_IDEAS, { enter: true, ifFree: true }).then(
      (r) => (r.kind === "sent" ? toast.ok(`Asked ${row.title}. Its ideas show here as it writes them down.`) : toast.err("It stands in the prompt and was not sent.")),
      (e: unknown) => toast.err(`Not asked: ${why(e)}`),
    );
  };

  return (
    <section className="kb-ideas" data-testid="ideas-page" aria-labelledby="kb-ideas-title">
      <header className="kb-ideas__top">
        <h1 id="kb-ideas-title">Ideas</h1>
        {queue !== undefined ? <Sessions queue={queue} /> : null}
        <AgentPick rows={rows} project={null} label="Ask an agent for ideas" testId="ideas-ask" disabled={busy} onPick={ask} />
        {chosen.length > 0 && queue !== undefined ? (
          <>
            <button type="button" className="kb-ideas__btn kb-ideas__btn--go" data-testid="ideas-start-chosen" disabled={busy} onClick={() => void startChosen(queue)}>
              {busy ? "Working…" : chosen.length === 1 ? "Start the chosen one" : `Start ${chosen.length} in parallel`}
            </button>
            <button type="button" className="kb-ideas__btn" data-testid="ideas-line-chosen" disabled={busy} onClick={() => void lineUpChosen()}>
              {chosen.length === 1 ? "Put it in line" : `Put ${chosen.length} in line`}
            </button>
          </>
        ) : null}
      </header>
      {query.isPending ? <StateCard kind="loading" title="Loading ideas" /> : null}
      {query.isError ? <StateCard kind="degraded" title="The ideas could not be read" reason={why(query.error)} /> : null}
      {query.data !== undefined && groups.length === 0 ? (
        <p className="kb-ideas__facts" data-testid="ideas-none">
          Nothing waits here. Agents write their proposals down with “kb idea add”, and an answer that ends with points has “Keep as ideas” under it.
        </p>
      ) : null}
      {queue !== undefined ? <IdeaLine queue={queue} waits={query.data?.waits} ideas={all} /> : null}
      {groups.map((g) => queue !== undefined && (
        <section key={g.project} aria-label={g.project} data-testid="ideas-project">
          <h2 dir="auto">{g.project}</h2>
          <ul className="kb-ideas__list">
            {g.ideas.map((i) => (
              <Item key={i.id} idea={i} rows={rows} now={now} how={queue} chosen={picked.has(i.id) && i.state === "open"} onChoose={(on) => choose(i.id, on)} />
            ))}
          </ul>
        </section>
      ))}
      {query.data !== undefined ? <Add groups={groups} rows={rows} /> : null}
    </section>
  );
}
