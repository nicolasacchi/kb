// KNOW2 - what he can do with an open memory. The press and its answer stand in the same place: the buttons give way
// to one line that says what was done, with Undo. Nothing is deleted here.
//
//   * "Not useful" does nothing yet: it opens two answers and keeps the keyboard, so Enter twice sets nothing aside.
//   * A memory that is set aside offers only Undo and the correction.
//   * What he writes under "What is right?" is kept with the verdict and the agent can read it.
//   * The request to the agent goes on the prompt as one line, never with Enter.

import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import type { MemoryAbout } from "../../../api/generated/MemoryAbout";
import type { MemoryRead } from "../../../api/generated/MemoryRead";
import type { MemoryReport } from "../../../api/generated/MemoryReport";
import type { MemoryVerdict } from "../../../api/generated/MemoryVerdict";
import { useConfirmOptional } from "../../../components/ConfirmProvider";
import { toast } from "../../../lib/toast";
import { useDraft } from "../../drafts";
import { DriveError, sendText } from "../../phone/driveApi";
import { useTermRail } from "../context";
import { useDesk, type Correction, type RowState } from "./desk";
import { askLine, flattenRef, memKey, openHref, reaches, reachesOthers, reportText, saidOf, type Memory } from "./knowledgeRows";
import { NOTE_MAX } from "./knowledgeWrite";
import { isOwn } from "./useSaved";
import { openTab } from "../../linksOut";

/** The keyboard goes to the first of these buttons that is there after the press. */
export type Go = (...acts: string[]) => void;

export const ENDED = "This terminal has ended.";

/** What is known of a memory now, whoever said it last. */
export interface Judged {
  gone: boolean;
  about: MemoryAbout | undefined;
  verdicts: readonly MemoryVerdict[];
  /** What took its place. */
  by: Correction | undefined;
  /** The reports that are still open. */
  reports: readonly MemoryReport[];
}

const NEVER_CONFIRM = async (): Promise<boolean> => false;

/** Writes on the prompt of this terminal, or in the message being written when the conversation is shown. Never with Enter. */
function usePrompt(): (text: string, done: string) => Promise<boolean> {
  const { termId, harness } = useTermRail();
  const realConfirm = useConfirmOptional();
  // Not a disabled button: that would drop the keyboard.
  const busy = useRef(false);
  return async (text: string, done: string): Promise<boolean> => {
    if (busy.current || termId === "") return false;
    busy.current = true;
    try {
      const res = await sendText({ termId, harness, viewer: null, confirm: realConfirm ?? NEVER_CONFIRM }, text, { enter: false });
      if (res.kind === "sent") {
        toast.ok(done);
        return true;
      }
      // Declined by him is silent; a missing confirm host is not.
      if (res.kind === "declined" && !realConfirm) toast.err("This needs a confirmation that is unavailable here");
    } catch (e) {
      toast.err(e instanceof DriveError ? e.detail : e instanceof Error ? e.message : "Could not write on the prompt");
    } finally {
      busy.current = false;
    }
    return false;
  };
}

function Undo({ act = "undo", label, onUndo }: { act?: string; label: string; onUndo: () => void }): ReactElement {
  return (
    <button type="button" className="kb-panel__btn" data-act={act} aria-label={`Undo: ${label}`} onClick={onUndo}>
      Undo
    </button>
  );
}

export function Verdict({ m, judged, read, st, go }: { m: Memory; judged: Judged; read: MemoryRead | undefined; st: RowState; go: Go }): ReactElement {
  const desk = useDesk();
  const { onPasted } = useTermRail();
  const prompt = usePrompt();
  const key = memKey(m);
  const { about, verdicts, by } = judged;
  const said = saidOf(verdicts, desk.project);
  const wide = reachesOthers(about, desk.mine);

  if (judged.gone) return <p className="kb-know__line">This memory no longer exists.</p>;

  if (by !== undefined) {
    const href = openHref(by);
    const mine = desk.corrected.has(key) || desk.wrote.has(memKey(by)) || isOwn(memKey(by));
    return (
      <div className="kb-know__judge" data-testid="kn-corrected">
        <p className="kb-know__line">
          <span>
            Corrected. Agents get the new one:{" "}
            {href === null ? (
              by.title
            ) : (
              <a href={href} target="_blank" rel="noreferrer" data-act="new">
                {by.title}
              </a>
            )}
          </span>
          {mine ? (
            <Undo
              label="corrected"
              onUndo={() => {
                go("undo", "useful");
                desk.undoCorrect(m, by);
              }}
            />
          ) : null}
        </p>
      </div>
    );
  }

  if (about?.forgotten) return <p className="kb-know__line">It was forgotten: agents do not get it.</p>;

  if (st.fresh) {
    return (
      <div className="kb-know__judge">
        <p className="kb-know__line">
          <span>Saved.</span>
          <Undo
            label="saved"
            onUndo={() => {
              desk.toField();
              void desk.undoAdd(m);
            }}
          />
        </p>
      </div>
    );
  }

  const correct = (right: string): void => {
    if (read !== undefined) desk.openForm({ old: read, right });
  };

  if (said.wrong) {
    return (
      <div className="kb-know__judge" data-testid="kn-wrong">
        <p className="kb-know__line">
          <span>{wide ? "Set aside in every project. kb gives it to no agent until it is corrected." : "Set aside. kb gives it to no agent until it is corrected."}</span>
          <Undo
            label="set aside"
            onUndo={() => {
              go("useful");
              desk.giveAgain(m, verdicts, "wrong");
            }}
          />
        </p>
        <Right m={m} verdicts={verdicts} saved={said.wrong.note ?? ""} st={st} prompt={prompt} canCorrect={read !== undefined} onCorrect={correct} onSent={onPasted} />
      </div>
    );
  }

  if (said.here) {
    return (
      <div className="kb-know__judge" data-testid="kn-here">
        <p className="kb-know__line">
          <span>
            kb no longer gives it to agents in {desk.project}.{wide || about === undefined ? "" : " No other project had it."}
          </span>
          <Undo
            label="set aside here"
            onUndo={() => {
              go("useful");
              desk.giveAgain(m, verdicts, "not_here");
            }}
          />
        </p>
      </div>
    );
  }

  const href = openHref(m);
  const items: MenuItem[] = [
    ...(desk.agent
      ? [
          {
            id: "put",
            label: "Put on the prompt",
            disabled: !desk.running,
            reason: desk.running ? undefined : ENDED,
            attrs: { "data-testid": "kn-put" },
            onSelect: () => {
              void prompt(flattenRef(m), "On the prompt. You press Enter.").then((sent) => {
                // PHONEMIN: what was written is under the phone's sheet, so it gives way (absent on a computer).
                if (sent) onPasted?.();
              });
            },
          },
        ]
      : []),
    ...(href === null ? [] : [{ id: "open", label: "Open in kb", attrs: { "data-testid": "kn-open" }, onSelect: () => openTab(href) }]),
    { id: "correct", label: "Correct it myself", disabled: read === undefined, attrs: { "data-testid": "kn-correct" }, onSelect: () => correct("") },
  ];
  const onKey = (e: KeyboardEvent): void => {
    if (e.key !== "Escape" || !st.asking) return;
    e.preventDefault();
    e.stopPropagation();
    go("not");
    desk.patch(key, { asking: false });
  };

  return (
    <div className="kb-know__judge" onKeyDown={onKey}>
      {about?.below_floor ? <p className="kb-know__note">Agents do not get it: its importance is set too low.</p> : null}
      {m.used ? <p className="kb-know__note">The agent named it later.</p> : null}
      <Reports m={m} judged={judged} closed={st.closed} go={go} />
      {st.just ? (
        <p className="kb-know__line">
          <span>Marked useful. kb will not ask if you still need it.</span>
          <Undo
            label="useful"
            onUndo={() => {
              go("useful");
              desk.useful(m, verdicts, false);
            }}
          />
        </p>
      ) : (
        <div className="kb-know__acts">
          <button
            type="button"
            className="kb-panel__btn"
            data-act="useful"
            aria-pressed={said.useful}
            onClick={() => {
              go(said.useful ? "useful" : "undo");
              desk.useful(m, verdicts, !said.useful);
            }}
          >
            Useful
          </button>
          <button
            type="button"
            className="kb-panel__btn"
            data-act="not"
            aria-expanded={st.asking === true}
            onClick={() => {
              go("not");
              desk.patch(key, { asking: !st.asking });
            }}
          >
            Not useful
          </button>
          <MoreMenu items={items} />
        </div>
      )}
      {st.asking ? (
        <div className="kb-know__answers" role="group" aria-label="Why is it not useful?">
          <button
            type="button"
            className="kb-know__answer"
            data-act="wrong"
            onClick={() => {
              go("undo");
              desk.setAside(m, verdicts, "wrong");
            }}
          >
            <b>Wrong or old</b>
            <span>{wide ? "kb gives it to no agent, in any project, until it is corrected." : "kb gives it to no agent until it is corrected."}</span>
          </button>
          {desk.project === null || reaches(about, desk.mine) ? (
            <button
              type="button"
              className="kb-know__answer"
              data-act="here"
              disabled={desk.project === null}
              onClick={() => {
                go("undo");
                desk.setAside(m, verdicts, "not_here");
              }}
            >
              <b>Not needed here</b>
              <span>{desk.project === null ? "The project of this terminal is not known." : `kb no longer gives it to agents in ${desk.project}.`}</span>
            </button>
          ) : null}
        </div>
      ) : null}
      {st.late ? <p className="kb-know__note">The request may still be on the prompt.</p> : null}
    </div>
  );
}

function MoreMenu({ items }: { items: MenuItem[] }): ReactElement {
  const box = useRef<HTMLSpanElement>(null);
  const [open, setOpen] = useState(false);
  useLayoutEffect(() => {
    if (open) box.current?.querySelector(".kb-know__menu")?.scrollIntoView?.({ block: "nearest" });
  }, [open]);
  return (
    <span ref={box} className="kb-know__more">
      <Menu
        items={items}
        align="end"
        className="kb-know__menu"
        onOpenChange={setOpen}
        trigger={({ toggle, ref, aria, triggerId }) => (
          <button ref={ref} id={triggerId} type="button" className="kb-panel__btn" data-act="more" {...aria} onClick={toggle}>
            More
          </button>
        )}
      />
    </span>
  );
}

/** What agents reported, over the buttons. "Useful" does not close a report: it does not say "right". */
function Reports({ m, judged, closed, go }: { m: Memory; judged: Judged; closed: readonly MemoryReport[] | undefined; go: Go }): ReactElement | null {
  const desk = useDesk();
  if (judged.reports.length > 0) {
    return (
      <div className="kb-know__report" data-testid="kn-report">
        {judged.reports.map((r) => (
          <p key={r.comment_id}>{reportText(r)}</p>
        ))}
        <button
          type="button"
          className="kb-panel__btn"
          data-act="right"
          onClick={() => {
            go("reopen");
            desk.closeReports(m, judged.reports);
          }}
        >
          It is right
        </button>
      </div>
    );
  }
  if (closed === undefined) return null;
  return (
    <p className="kb-know__line" data-testid="kn-report-closed">
      <span>Report closed.</span>
      <Undo
        act="reopen"
        label="report closed"
        onUndo={() => {
          go("right");
          desk.openReports(m, closed);
        }}
      />
    </p>
  );
}

/** After "Wrong or old": what is right, and the two ways to put it so. Never required. */
function Right({
  m,
  verdicts,
  saved,
  st,
  prompt,
  canCorrect,
  onCorrect,
  onSent,
}: {
  m: Memory;
  verdicts: readonly MemoryVerdict[];
  saved: string;
  st: RowState;
  prompt: ReturnType<typeof usePrompt>;
  canCorrect: boolean;
  onCorrect: (right: string) => void;
  onSent: (() => void) | undefined;
}): ReactElement {
  const desk = useDesk();
  const key = memKey(m);
  const field = useId();
  const hint = useId();
  const [draft, setDraft] = useDraft(desk.termId, `right ${key}`);
  const [touched, setTouched] = useState(draft !== "");
  const words = touched ? draft : saved;
  const keep = async (): Promise<void> => {
    const text = words.trim();
    if (!touched || text === saved.trim()) return;
    if (await desk.note(m, verdicts, text)) {
      setDraft((now) => (now.trim() === text ? "" : now));
      setTouched(false);
    }
  };
  const ask = async (): Promise<void> => {
    if (!desk.running) return;
    void keep();
    if (!(await prompt(askLine(m, words), "Ready to send. You press Enter."))) return;
    desk.patch(key, { asked: true });
    onSent?.();
  };
  const onKey = (e: KeyboardEvent<HTMLInputElement>): void => {
    if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
    e.preventDefault();
    if (desk.agent && desk.running) void ask();
    else void keep();
  };
  const note = st.asked ? "Ready to send. You press Enter." : desk.agent && !desk.running ? ENDED : desk.agent && desk.read.has(key) ? "This session has already read it." : "";
  return (
    <div className="kb-know__right">
      <label htmlFor={field}>What is right? (optional)</label>
      <input
        id={field}
        type="text"
        className="kb-panel__field"
        data-testid="kn-right"
        aria-describedby={hint}
        maxLength={NOTE_MAX}
        value={words}
        onChange={(e) => {
          setTouched(true);
          setDraft(e.target.value);
        }}
        onBlur={() => void keep()}
        onKeyDown={onKey}
      />
      <p id={hint} className="kb-know__note">
        The agent can read this.
      </p>
      <div className="kb-know__ways">
        {desk.agent ? (
          <button type="button" className="kb-panel__btn kb-panel__btn--main" data-act="ask" disabled={!desk.running} onClick={() => void ask()}>
            Ask the agent
          </button>
        ) : null}
        <button
          type="button"
          className="kb-panel__btn"
          data-act="mine"
          disabled={!canCorrect}
          onClick={() => {
            void keep();
            onCorrect(words.trim());
          }}
        >
          Correct it myself
        </button>
      </div>
      {note === "" ? null : (
        <p className="kb-know__note" data-testid="kn-note">
          {note}
        </p>
      )}
    </div>
  );
}
