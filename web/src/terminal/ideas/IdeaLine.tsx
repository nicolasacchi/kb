// The ideas that kb starts by itself, one after the other (server side: terminal/idea_queue.rs), and what the sessions
// of ideas are started with. Both are the daemon's: every device shows the same.

import { useId, useState, type ReactElement } from "react";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { toast } from "../../lib/toast";
import { isModelName, modelChoices, rememberModel, usedModels } from "../model/models";
import { HARNESSES } from "./ideas";
import { intoLine, outOfLine, setQueue, type IdeaQueue, type IdeaQueueSet, type ProjectIdea } from "./ideasApi";
import { why } from "./useIdeas";

const AT_ONCE = [1, 2, 3, 4, 5, 6];

function change({ on, at_once, harness, model }: IdeaQueue, to: Partial<IdeaQueueSet>): void {
  setQueue({ on, at_once, harness, model, ...to }).catch((e: unknown) => toast.err(`Not changed: ${why(e)}`));
}

/** The tool and the model of the new sessions, those of a press as well as those of the line. */
export function Sessions({ queue }: { queue: IdeaQueue }): ReactElement {
  const listId = useId();
  // What is being typed; null: what the daemon has.
  const [typed, setTyped] = useState<string | null>(null);
  const { harness } = queue;
  const model = typed ?? queue.model ?? "";
  const bad = model.trim() !== "" && !isModelName(model.trim());
  const keep = (): void => {
    const name = model.trim();
    if (bad || typed === null) return;
    setTyped(null);
    if (name === (queue.model ?? "")) return;
    if (name !== "") rememberModel(harness, name);
    change(queue, { model: name === "" ? undefined : name });
  };
  return (
    <>
      <label>
        New sessions in{" "}
        <select className="kb-ideas__pick" data-testid="ideas-harness" value={harness} onChange={(e) => change(queue, { harness: e.target.value, model: undefined })}>
          {HARNESSES.map((h) => (
            <option key={h} value={h}>
              {launchHarnessLabel(h)}
            </option>
          ))}
        </select>
      </label>
      <label>
        Model{" "}
        <input
          type="text"
          className="kb-ideas__model"
          list={listId}
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
          placeholder="its own choice"
          data-testid="ideas-model"
          aria-invalid={bad}
          value={model}
          onChange={(e) => setTyped(e.target.value)}
          onBlur={keep}
          onKeyDown={(e) => {
            if (e.key === "Enter") keep();
          }}
        />
        <datalist id={listId}>
          {modelChoices(harness, usedModels(harness), [], []).map((m) => (
            <option key={m} value={m} />
          ))}
        </datalist>
      </label>
    </>
  );
}

export function IdeaLine({ queue, waits, ideas }: { queue: IdeaQueue; waits: string | undefined; ideas: readonly ProjectIdea[] }): ReactElement | null {
  const line = queue.ids.map((id) => ideas.find((i) => i.id === id)).filter((i) => i !== undefined);
  if (line.length === 0 && !queue.on) return null;
  const run = (what: Promise<unknown>): void => void what.catch((e: unknown) => toast.err(why(e)));
  return (
    <section className="kb-ideas__line" aria-label="In line" data-testid="ideas-line">
      <h2>In line</h2>
      <div className="kb-ideas__acts">
        <label className="kb-ideas__what">
          <input type="checkbox" data-testid="ideas-line-on" checked={queue.on} onChange={(e) => change(queue, { on: e.target.checked })} />
          <span>Start them by themselves, one after the other in a project</span>
        </label>
        <label>
          At most{" "}
          <select className="kb-ideas__pick kb-ideas__pick--n" data-testid="ideas-line-most" value={queue.at_once} onChange={(e) => change(queue, { at_once: Number(e.target.value) })}>
            {AT_ONCE.map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
          </select>{" "}
          at work
        </label>
      </div>
      <p className="kb-ideas__facts" role="status" data-testid="ideas-line-state">
        {line.length === 0
          ? "Nothing is in line. Put an idea in line below."
          : !queue.on
            ? "Turned off: nothing starts by itself."
            : waits !== undefined
              ? `The next one waits. ${waits}`
              : "The next one starts by itself."}
      </p>
      <ol className="kb-ideas__list">
        {line.map((idea, at) => (
          <li key={idea.id} className="kb-ideas__next" data-testid="ideas-line-item">
            <span dir="auto">{`${at + 1}. ${idea.title}`}</span>
            <span className="kb-ideas__facts">{idea.project}</span>
            <span className="kb-ideas__acts">
              {at > 0 ? (
                <button type="button" className="kb-ideas__btn" data-testid="ideas-line-first" onClick={() => run(intoLine(idea.id, true))}>
                  First
                </button>
              ) : null}
              <button type="button" className="kb-ideas__btn" data-testid="ideas-line-out" onClick={() => run(outOfLine(idea.id))}>
                Take out
              </button>
            </span>
          </li>
        ))}
      </ol>
    </section>
  );
}
