// The ideas that kb starts by itself, one after the other (server side: terminal/idea_queue.rs), and what the sessions
// of ideas are started with. Both are the daemon's: every device shows the same.

import { useId, useState, type ReactElement } from "react";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { toast } from "../../lib/toast";
import { isModelName, modelChoices, rememberModel, usedModels } from "../model/models";
import { HourRange } from "../push/HourRange";
import { deviceZone } from "../push/device";
import { HARNESSES } from "./ideas";
import { fetchIdeas, intoLine, outOfLine, setQueue, type IdeaHours, type IdeaQueue, type IdeaQueueSet, type ProjectIdea } from "./ideasApi";
import { why } from "./useIdeas";

const AT_ONCE = [1, 2, 3, 4, 5, 6];

/** What is offered first: the night, on this device's clock. */
const night = (): IdeaHours => ({ from: 23 * 60, to: 7 * 60, zone: deviceZone() });

let last: Promise<unknown> = Promise.resolve();

/** The route takes all settings at once. So one change after the other, each made to what the daemon has by then: the
 * page may not show the change before it yet. */
function change(to: (now: IdeaQueue) => Partial<IdeaQueueSet>): void {
  const one = async (): Promise<void> => {
    const { queue } = await fetchIdeas();
    const { on, at_once, harness, model, hours } = queue;
    await setQueue({ on, at_once, harness, model, hours, ...to(queue) });
  };
  last = last.then(one).catch((e: unknown) => toast.err(`Not changed: ${why(e)}`));
}

// The value is read at the press: a field shows what the daemon has again before the change is made.
const setOn = (on: boolean): void => change(() => ({ on }));
const setAtOnce = (at_once: number): void => change(() => ({ at_once }));
const setHarness = (harness: string): void => change(() => ({ harness, model: undefined }));
const setHours = (on: boolean): void => change(() => ({ hours: on ? night() : undefined }));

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
    change(() => ({ model: name === "" ? undefined : name }));
  };
  return (
    <>
      <label>
        New sessions in{" "}
        <select className="kb-ideas__pick" data-testid="ideas-harness" value={harness} onChange={(e) => setHarness(e.target.value)}>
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
  const { hours } = queue;
  const run = (what: Promise<unknown>): void => void what.catch((e: unknown) => toast.err(why(e)));
  return (
    <section className="kb-ideas__line" aria-label="In line" data-testid="ideas-line">
      <h2>In line</h2>
      <div className="kb-ideas__acts">
        <label className="kb-ideas__what">
          <input type="checkbox" data-testid="ideas-line-on" checked={queue.on} onChange={(e) => setOn(e.target.checked)} />
          <span>Start them by themselves, one after the other in a project</span>
        </label>
        <label>
          At most{" "}
          <select className="kb-ideas__pick kb-ideas__pick--n" data-testid="ideas-line-most" value={queue.at_once} onChange={(e) => setAtOnce(Number(e.target.value))}>
            {AT_ONCE.map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
          </select>{" "}
          at work
        </label>
      </div>
      <div className="kb-ideas__acts" role="group" aria-label="Hours">
        <label className="kb-ideas__what">
          <input type="checkbox" data-testid="ideas-hours-on" checked={hours !== undefined} onChange={(e) => setHours(e.target.checked)} />
          <span>Only at certain hours</span>
        </label>
        {hours !== undefined ? (
          <>
            <HourRange testid="ideas-hours" className="kb-ideas__pick kb-ideas__pick--n" from={hours.from} to={hours.to} onChange={(to) => change((now) => ({ hours: now.hours && { ...now.hours, ...to } }))} />
            <span className="kb-ideas__facts" data-testid="ideas-hours-note">
              {`On the clock of ${hours.zone ?? "the kb server"}. What runs when they end goes on.`}
            </span>
          </>
        ) : null}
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
