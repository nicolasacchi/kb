// AGENTVIEW - one agent: who it is and how it stands, what it was asked, what it did, what it does now or gave back.
// The one component for it, in the Agents tab and in the large view, on a computer and on the phone, for Claude Code
// and for omp.
//
// How it stands is what the list says, always. The rest is what the daemon reads in the agent's log
// (`kb-agent-about/1`): the counts, the first sentences and the fields of an answer are its work, nothing is worked out
// here. What is not known has a plain sentence in its place. The parts keep their order and their place, and
// everything long is closed until it is pressed. Every string of an agent is a text node or goes through ConvMarkdown.

import { useRef, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import type { TermAgentAbout } from "../../api/generated/TermAgentAbout";
import type { TermAgentAsked } from "../../api/generated/TermAgentAsked";
import type { TermAgentField } from "../../api/generated/TermAgentField";
import type { TermAgentGave } from "../../api/generated/TermAgentGave";
import type { TermAgentGroup } from "../../api/generated/TermAgentGroup";
import type { TermAgentLater } from "../../api/generated/TermAgentLater";
import type { TermAgentStep } from "../../api/generated/TermAgentStep";
import type { TermAgentStepKind } from "../../api/generated/TermAgentStepKind";
import type { TermAgentValue } from "../../api/generated/TermAgentValue";
import { toast } from "../../lib/toast";
import { useAgentAbout, useAgentAsked, useAgentSteps, useReadAsked, type AgentId } from "../../hooks/useAgentAbout";
import { ConvIcon, ConvPhoneContext } from "../convview/ConvIcon";
import { ConvMarkdown } from "../convview/ConvMarkdown";
import { copyTextOk } from "../convview/ConvText";
import { EMPTY_CTX, type LinkCtx } from "../convview/convLinks";
import { quoteOnPrompt } from "../quote/quote";
import { ConvQuoteContext } from "../quote/quoteContext";
import { clockTime, groupText, isLong, isLongValue } from "./aboutText";
import { answerMarkdown } from "./answerMarkdown";
import { RowWords, StateGlyph, type AgentsWhere } from "./AgentsList";
import { agentQuiet, agentStateText, failedText, rowLine, tryText, type AgentRow } from "./agentsModel";
import { setFold, useAgentsTab } from "./agentsTab";
import "../convview/convview.css";
import "../convview/convphone.css";
import "./agents.css";

/** How many fields of an answer show before "Show everything". */
export const FIRST_FIELDS = 6;

export interface AgentGlanceProps {
  where: AgentsWhere;
  row: AgentRow;
  asOf: number;
  now: number;
  /** The name of another agent of the list, for "started by". */
  labelOf(id: string): string;
  /** The view around it has the name in its head. */
  nameless?: boolean;
  /** Where the whole of the agent is, for when the summary is not there: the large view and the tab say it in their words. */
  elsewhere: string;
  /** Open another agent of the same workflow: one whose result this one works on. */
  onAgent(id: string): void;
  /** A quote went to the prompt: what covers the terminal makes room. */
  onQuoted?(): void;
}

/** What the parts of the page share. */
interface Shared {
  id: AgentId;
  /** The lasting key of the row: what was opened out stays so when the agent is tried again. */
  key: string;
  phone: boolean;
  ctx: LinkCtx;
  open: boolean;
  partial: boolean;
  give(text: string | (() => Promise<string>), to: "copy" | "quote"): void;
}

export function AgentGlance({ where, row, asOf, now, labelOf, nameless = false, elsewhere, onAgent, onQuoted }: AgentGlanceProps): ReactElement {
  const { agent } = row;
  const id: AgentId = { termId: where.termId, sid: where.sid, run: row.run, agent: agent.id };
  const open = agent.state === "open";
  const { about, state } = useAgentAbout(id, open, agent.readable);
  const { phone, harness = "" } = where;
  const busy = useRef(false);
  const give = (text: string | (() => Promise<string>), to: "copy" | "quote"): void => {
    const send = (whole: string): void => {
      if (to === "quote") quoteOnPrompt(where.termId, harness, whole, onQuoted);
      else
        void copyTextOk(whole).then((ok) => {
          if (ok) toast.ok("Copied");
        });
    };
    if (typeof text === "string") return send(text);
    if (busy.current) return;
    busy.current = true;
    text()
      // Never a part of it in the place of the whole.
      .then(send, () => toast.err("The whole request could not be read. Try again."))
      .finally(() => {
        busy.current = false;
      });
  };
  const s: Shared = { id, key: row.key, phone, ctx: where.linkCtx ?? EMPTY_CTX, open, partial: about?.partial === true, give };
  const again = tryText(agent.tries);
  const quiet = [...agentQuiet(agent, now), ...(agent.parent !== undefined ? [`started by ${labelOf(agent.parent)}`] : []), ...(again !== "" ? [again] : [])];
  return (
    <article className="kb-glance" data-testid="agent-glance" data-agent={agent.id} data-state={agent.state} aria-label={`Agent ${agent.label}`} {...(phone ? { "data-phone": "" } : {})}>
      <header className="kb-glance__head">
        {nameless ? null : (
          <h3 className="kb-glance__name" data-testid="agent-name">
            {agent.label}
          </h3>
        )}
        <p className="kb-glance__state" data-testid="agent-state">
          <span className="kb-agents__mark">
            <StateGlyph state={agent.state} />
          </span>
          {agentStateText(agent, now)}
        </p>
      </header>
      {agent.state === "failed" ? <Trouble why={agent.why ?? about?.trouble?.why} text={about?.trouble?.text ?? agent.said} /> : null}
      {!agent.readable ? (
        <p className="kb-glance__none">Its log is not there.</p>
      ) : about !== null ? (
        <Parts about={about} row={row} asOf={asOf} s={s} onAgent={onAgent} />
      ) : state === "none" ? (
        <p className="kb-glance__none" data-testid="agent-no-summary">{`Its summary is not available. ${elsewhere}`}</p>
      ) : state === "failed" ? (
        <p className="kb-glance__none" role="status">
          This agent cannot be read now. It is tried again.
        </p>
      ) : (
        <Loading open={open} />
      )}
      {quiet.length > 0 ? (
        <p className="kb-glance__quiet" data-testid="agent-quiet">
          {quiet.join(" \u00b7 ")}
          {again !== "" ? <span className="kb-glance__quietline">This page tells the last try.</span> : null}
        </p>
      ) : null}
    </article>
  );
}

function Trouble({ why, text }: { why: Parameters<typeof failedText>[0]; text: string | undefined }): ReactElement {
  return (
    <div className="kb-glance__trouble" role="note" data-testid="agent-trouble">
      <p className="kb-glance__troubleh">{failedText(why)}</p>
      {text ? <p className="kb-glance__plain">{text}</p> : null}
    </div>
  );
}

/** The titles stand where they will stay; what is under them is on its way. */
function Loading({ open }: { open: boolean }): ReactElement {
  return (
    <div data-testid="agent-loading">
      <span className="kb-glance__sr" role="status">
        Loading the agent
      </span>
      {["Asked", "Did", open ? "Doing now" : "Gave back"].map((t) => (
        <section key={t} className="kb-glance__part">
          <h4 className="kb-glance__h">{t}</h4>
          <span className="kb-glance__bar" aria-hidden="true" />
        </section>
      ))}
    </div>
  );
}

function Parts({ about, row, asOf, s, onAgent }: { about: TermAgentAbout; row: AgentRow; asOf: number; s: Shared; onAgent(id: string): void }): ReactElement {
  const { gave } = about;
  return (
    <>
      <Asked asked={about.asked} s={s} onAgent={onAgent} />
      <Did about={about} s={s} />
      {s.open ? <DoingNow about={about} row={row} asOf={asOf} /> : null}
      {!s.open || gave !== undefined ? <Gave gave={gave} finished={row.agent.state === "finished"} s={s} /> : null}
    </>
  );
}

function Part({ title, more, acts, name, children }: { title: string; more?: string; acts?: ReactElement | null; name: string; children: ReactNode }): ReactElement {
  return (
    <section className="kb-glance__part" data-testid={`agent-${name}`} aria-label={title}>
      <header className="kb-glance__parthead">
        <h4 className="kb-glance__h">{title}</h4>
        {more ? <span className="kb-glance__more">{more}</span> : null}
        {acts ?? null}
      </header>
      {children}
    </section>
  );
}

/** Copy and Quote of a part, as an answer has them in the Conversation view. */
function Acts({ what, text, s }: { what: string; text: string | (() => Promise<string>); s: Shared }): ReactElement {
  const px = s.phone ? 20 : 14;
  return (
    <span className="kb-glance__acts">
      <button type="button" className="kb-glance__act" data-testid={`agent-copy-${what}`} aria-label={`Copy the ${what}`} title={`Copy the ${what}`} onClick={() => s.give(text, "copy")}>
        <ConvIcon name="copy" phone={s.phone} />
      </button>
      <button
        type="button"
        className="kb-glance__act"
        data-testid={`agent-quote-${what}`}
        aria-label={`Quote the ${what}`}
        title={`Put the ${what} on the prompt, quoted`}
        onClick={() => s.give(text, "quote")}
      >
        <Icon.Quote width={px} height={px} aria-hidden="true" focusable={false} />
      </button>
    </span>
  );
}

/** A closed line of the page. It stays as it was left while the terminal's session is the same. */
function Fold({ id, text, s, children }: { id: string; text: string; s: Shared; children(): ReactNode }): ReactElement {
  const { termId, sid } = s.id;
  const fold = `agent:${s.key}:${id}`;
  const open = useAgentsTab(termId, sid).folds.get(fold) === true;
  return (
    <>
      <button type="button" className="kb-agents__fold" data-testid={`agent-fold-${id}`} aria-expanded={open} onClick={() => setFold(termId, sid, fold, !open)}>
        <ConvIcon name="chevron" phone={s.phone} />
        <span className="kb-agents__foldtext">{text}</span>
      </button>
      {open ? <div className="kb-glance__in">{children()}</div> : null}
    </>
  );
}

/** Markdown of an agent, drawn as in the Conversation view: raw HTML in it is text. */
function Doc({ text, at, s }: { text: string; at: string; s: Shared }): ReactElement {
  return (
    <div className="kb-convview kb-glance__doc" {...(s.phone ? { "data-phone": "" } : {})}>
      <ConvPhoneContext.Provider value={s.phone}>
        {/* The part has its own Quote. */}
        <ConvQuoteContext.Provider value={null}>
          <ConvMarkdown text={text} ctx={s.ctx} hitKey={`${s.key}:${at}:0`} />
        </ConvQuoteContext.Provider>
      </ConvPhoneContext.Provider>
    </div>
  );
}

const Note = ({ children }: { children: ReactNode }): ReactElement => <p className="kb-glance__note">{children}</p>;

/* ---- asked ---- */

const flat = (text: string): string => text.replace(/\s+/g, " ").trim();

function Asked({ asked, s, onAgent }: { asked: TermAgentAsked | undefined; s: Shared; onAgent(id: string): void }): ReactElement {
  const readAll = useReadAsked(s.id);
  if (asked === undefined) {
    return (
      <Part title="Asked" name="asked">
        <Note>{s.partial ? "Still being read." : "Its request was not found in the log."}</Note>
      </Part>
    );
  }
  const later = asked.later.length + asked.later_more;
  return (
    <Part title="Asked" name="asked" acts={<Acts what="request" text={asked.cut ? readAll : asked.text} s={s} />}>
      <p className="kb-glance__plain" data-testid="agent-asked-first">
        {asked.first}
      </p>
      {asked.cut || flat(asked.text) !== flat(asked.first) ? (
        <Fold id="request" text="Show the whole request" s={s}>
          {() => (asked.cut ? <WholeRequest start={asked.text} s={s} /> : <Doc text={asked.text} at="asked" s={s} />)}
        </Fold>
      ) : null}
      {asked.operator !== undefined ? (
        <Fold id="operator" text="Your words to the workflow" s={s}>
          {() => <Words text={asked.operator?.text ?? ""} cut={asked.operator?.cut === true} />}
        </Fold>
      ) : null}
      {asked.context !== undefined ? (
        <Fold id="context" text="Shared with the others" s={s}>
          {() => <Words text={asked.context?.text ?? ""} cut={asked.context?.cut === true} />}
        </Fold>
      ) : null}
      {later > 0 ? (
        <Fold id="later" text={`${later} later ${later === 1 ? "message" : "messages"}`} s={s}>
          {() => (
            <>
              {asked.later_more > 0 ? <Note>{`${asked.later_more} older ${asked.later_more === 1 ? "one is" : "ones are"} not shown.`}</Note> : null}
              {asked.later.map((m, i) => (
                <Later key={`${m.at_unix ?? ""} ${i}`} m={m} />
              ))}
            </>
          )}
        </Fold>
      ) : null}
      {asked.after.length > 0 ? (
        <p className="kb-glance__after" data-testid="agent-after">
          Works on the result of:{" "}
          {asked.after.map((r) => (
            <button key={r.id} type="button" className="kb-glance__ref" onClick={() => onAgent(r.id)}>
              {r.label}
            </button>
          ))}
        </p>
      ) : null}
    </Part>
  );
}

function WholeRequest({ start, s }: { start: string; s: Shared }): ReactElement {
  const { text, cut, failed } = useAgentAsked(s.id, true);
  return (
    <>
      <Doc text={text ?? start} at="asked" s={s} />
      {failed ? <Note>The rest of it could not be read.</Note> : text === null ? <Note>Loading the rest</Note> : cut ? <Note>This is not all of it.</Note> : null}
    </>
  );
}

function Words({ text, cut }: { text: string; cut: boolean }): ReactElement {
  return (
    <>
      <p className="kb-glance__plain">{text}</p>
      {cut ? <Note>This is not all of it.</Note> : null}
    </>
  );
}

function Later({ m }: { m: TermAgentLater }): ReactElement {
  return (
    <div className="kb-glance__later" data-testid="agent-later">
      {m.from !== undefined ? <p className="kb-glance__note">{`From ${m.from}:`}</p> : null}
      <Words text={m.text} cut={m.cut} />
    </div>
  );
}

/* ---- did ---- */

function Did({ about, s }: { about: TermAgentAbout; s: Shared }): ReactElement {
  const { did, partial, rev } = about;
  const steps = did?.steps ?? 0;
  const groups = did?.groups ?? [];
  return (
    <Part title="Did" name="did" more={steps > 0 ? `${steps} ${steps === 1 ? "step" : "steps"}` : ""}>
      {steps === 0 && !partial ? <Note>{s.open ? "No steps yet." : "No steps."}</Note> : null}
      {groups.map((g) => (
        <Group key={g.kind} g={g} all={groups} rev={rev} s={s} />
      ))}
      {partial ? <Note>Still being read, the numbers will grow.</Note> : null}
    </Part>
  );
}

function Group({ g, all, rev, s }: { g: TermAgentGroup; all: readonly TermAgentGroup[]; rev: string | undefined; s: Shared }): ReactElement {
  return (
    <Fold id={g.kind} text={groupText(g, all)} s={s}>
      {() => <Steps kind={g.kind} rev={rev} s={s} />}
    </Fold>
  );
}

function Steps({ kind, rev, s }: { kind: TermAgentStepKind; rev: string | undefined; s: Shared }): ReactElement {
  const { steps, failed } = useAgentSteps(s.id, kind, rev, s.partial);
  if (steps === null) return <Note>{failed ? "The steps could not be read." : "Loading steps"}</Note>;
  return (
    <>
      {kind === "changed" ? <Note>Files changed through commands are not counted here.</Note> : null}
      {steps.more > 0 ? <Note>{`${steps.more} older ${steps.more === 1 ? "step is" : "steps are"} not shown.`}</Note> : null}
      <ul className="kb-glance__steps" role="list" data-testid={`agent-steps-${kind}`}>
        {steps.steps.map((x) => (
          <Step key={x.n} x={x} />
        ))}
      </ul>
    </>
  );
}

function stepResult(x: TermAgentStep): string {
  if (x.result === "failed") return x.note ? `failed: ${x.note}` : "failed";
  if (x.result === "unclear") return x.note ? `${x.note} \u00b7 result not known` : "result not known";
  if (x.result === "open") return "still running";
  return x.note ?? "";
}

function Step({ x }: { x: TermAgentStep }): ReactElement {
  const says = stepResult(x);
  return (
    <li className="kb-glance__step" data-testid="agent-step" data-result={x.result}>
      <span className="kb-glance__target">{x.target ?? x.tool}</span>
      <span className="kb-glance__stepfacts">
        {x.target !== undefined ? <span>{x.tool}</span> : null}
        {x.at_unix !== undefined ? <span>{clockTime(x.at_unix)}</span> : null}
        {says !== "" ? <span className="kb-glance__result">{says}</span> : null}
      </span>
    </li>
  );
}

/* ---- doing now ---- */

function DoingNow({ about, row, asOf }: { about: TermAgentAbout; row: AgentRow; asOf: number }): ReactElement {
  const { agent } = row;
  const line = rowLine(agent, asOf);
  const answered = about.gave !== undefined && !about.gave.worked_on && agent.pending === undefined;
  return (
    <Part title="Doing now" name="now">
      {/* Two parts of a fixed height: another call or other words move nothing under them. */}
      <p className="kb-glance__doing" data-testid="agent-now-doing" title={answered ? undefined : [line.text, line.tail].join(" ").trim()} {...(line.warn && !answered ? { "data-warn": "" } : {})}>
        {answered ? "It has answered." : <RowWords line={line} />}
      </p>
      <p className="kb-glance__said" data-testid="agent-now-said" title={about.words?.text}>
        {about.words !== undefined ? `It said: ${about.words.text}` : ""}
      </p>
    </Part>
  );
}

/* ---- gave back ---- */

/** The first sentence is in the answer that is shown under it. */
function inAnswer(gave: TermAgentGave): boolean {
  const first = flat(gave.first);
  if (first === "" || gave.fields === undefined) return true;
  return gave.fields.slice(0, FIRST_FIELDS).some((f) => f.value.kind === "text" && flat(f.value.text).includes(first));
}

function Gave({ gave, finished, s }: { gave: TermAgentGave | undefined; finished: boolean; s: Shared }): ReactElement {
  const { termId, sid } = s.id;
  const fold = `agent:${s.key}:answer`;
  const all = useAgentsTab(termId, sid).folds.get(fold) === true;
  if (gave === undefined) {
    return (
      <Part title="Gave back" name="gave">
        <Note>{s.partial ? "Still being read." : finished ? "It gave nothing back." : "It stopped before it gave anything back."}</Note>
      </Part>
    );
  }
  const { fields } = gave;
  const long = fields !== undefined ? fields.length > FIRST_FIELDS || fields.some((f) => isLongValue(f.value)) : isLong(gave.text ?? "");
  return (
    <Part title="Gave back" name="gave" acts={<Acts what="result" text={answerMarkdown(gave)} s={s} />}>
      {inAnswer(gave) ? null : <p className="kb-glance__plain">{gave.first}</p>}
      <div data-testid="agent-answer" {...(long && !all ? { "data-short": "" } : {})}>
        {fields !== undefined ? (
          <Fields fields={all ? fields : fields.slice(0, FIRST_FIELDS)} at="gave" s={s} />
        ) : (
          <div className="kb-glance__clamp">
            <Doc text={gave.text ?? ""} at="gave" s={s} />
          </div>
        )}
      </div>
      {long ? (
        <button type="button" className="kb-glance__all" data-testid="agent-answer-all" aria-expanded={all} onClick={() => setFold(termId, sid, fold, !all)}>
          {all ? "Show less" : "Show everything"}
        </button>
      ) : null}
      {gave.times > 1 ? <Note>{`The last of ${gave.times} answers.`}</Note> : null}
      {gave.cut ? <Note>This is not all of it.</Note> : null}
      {gave.worked_on ? <Note>It went on working after this.</Note> : null}
    </Part>
  );
}

function Fields({ fields, at, s }: { fields: readonly TermAgentField[]; at: string; s: Shared }): ReactElement {
  return (
    <dl className="kb-glance__fields">
      {fields.map((f, i) => (
        <div key={`${i} ${f.name}`} className="kb-glance__field" data-testid="agent-field" data-kind={f.value.kind}>
          {f.label !== "" ? <dt>{f.label}</dt> : null}
          <dd>
            <Value v={f.value} at={`${at}.${i}`} s={s} />
          </dd>
        </div>
      ))}
    </dl>
  );
}

function Value({ v, at, s }: { v: TermAgentValue; at: string; s: Shared }): ReactElement {
  switch (v.kind) {
    case "text":
      return (
        <div className="kb-glance__clamp">
          <Doc text={v.text} at={at} s={s} />
        </div>
      );
    case "flag":
      return <>{v.on ? "Yes" : "No"}</>;
    case "number":
      return <>{v.text}</>;
    case "empty":
      return <span className="kb-glance__empty">Nothing</span>;
    case "list":
      return (
        <div className="kb-glance__clamp">
          <ul className="kb-glance__list">
            {v.items.map((x, i) => (
              <li key={i}>{x}</li>
            ))}
          </ul>
          {v.more > 0 ? <Note>{`${v.more} more`}</Note> : null}
        </div>
      );
    case "records":
      return (
        <div className="kb-glance__clamp">
          <ol className="kb-glance__records">
            {v.records.map((r, i) => (
              <li key={i}>
                <Fields fields={r} at={`${at}.${i}`} s={s} />
              </li>
            ))}
          </ol>
          {v.more > 0 ? <Note>{`${v.more} more`}</Note> : null}
        </div>
      );
    case "record":
      return (
        <div className="kb-glance__clamp">
          <Fields fields={v.fields} at={at} s={s} />
        </div>
      );
  }
}
