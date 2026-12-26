// The messages marked "Send when done" (`whenDone.ts`): the chip of a terminal, over the pane or at the foot of a
// conversation, and the ones that did not go, on the To review page. Each says its first words, where it stands and
// what can be decided about it. Prompt text is a text node and is in no address. A turn that failed stands before them
// (`goOn.ts`): they share the place, and the agent goes on with it first.

import { useId, useState, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import type { TermGoOn } from "../../api/generated/TermGoOn";
import { useNowTick } from "../../hooks/useNowTick";
import { GO_ON_LABEL, GO_ON_OFF_LABEL, GO_ON_TITLE, stopNote, useGoOnSwitch } from "../goOn/goOn";
import type { MarkedPrompt } from "./promptsApi";
import { needsLook, useMarked, useWhenDoneAct, whenDoneNote, type WhenDoneAct } from "./whenDone";
import "./whenDone.css";

const KEPT = "The text stays in the prompt queue";

/** What the operator can decide, by where the message stands. */
function choices(m: MarkedPrompt): ReadonlyArray<{ act: WhenDoneAct; label: string; title?: string }> {
  switch (m.item.when_done?.state) {
    case "armed":
      return [
        { act: "now", label: "Send now" },
        { act: "keep", label: "Cancel", title: KEPT },
      ];
    case "unsure":
    case "written":
      return [
        { act: "sent", label: "It was sent" },
        { act: "keep", label: "Not sent", title: KEPT },
      ];
    case "ended":
      return [{ act: "keep", label: "OK", title: KEPT }];
    default:
      return [];
  }
}

/** Where one marked message stands, with its buttons. */
export function WhenDoneMark({ m }: { m: MarkedPrompt }): ReactElement | null {
  const act = useWhenDoneAct();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const noteId = useId();
  const mark = m.item.when_done;
  if (mark === undefined) return null;
  const press = async (what: WhenDoneAct): Promise<void> => {
    if (busy) return;
    setBusy(true);
    setFailed(null);
    setFailed(await act(m, what));
    setBusy(false);
  };
  return (
    <div className="kb-whendone__mark" data-testid="when-done-mark" data-state={mark.state}>
      <p className="kb-whendone__note" id={noteId} role="status" data-testid="when-done-note">
        {failed ?? whenDoneNote(mark)}
      </p>
      {choices(m).map((c) => (
        <button
          key={c.act}
          type="button"
          className="kb-whendone__btn"
          data-testid={`when-done-${c.act}`}
          // Not `disabled`: the button that was pressed keeps the keyboard.
          aria-disabled={busy}
          aria-describedby={noteId}
          title={c.title}
          onClick={() => void press(c.act)}
        >
          {c.label}
        </button>
      ))}
    </div>
  );
}

/** So much of a message is shown; the queue has all of it. */
const FIRST_CHARS = 200;

function Rows({ items }: { items: readonly MarkedPrompt[] }): ReactElement {
  return (
    <ul className="kb-whendone__list">
      {items.map((m) => (
        <li key={m.item.id} className="kb-whendone__item" data-testid="when-done-item" data-id={m.item.id}>
          <p className="kb-whendone__text" dir="auto" title={m.item.text} data-testid="when-done-text">
            {m.item.text.replace(/\s+/g, " ").slice(0, FIRST_CHARS)}
          </p>
          <WhenDoneMark m={m} />
        </li>
      ))}
    </ul>
  );
}

const OFFERS = { on: GO_ON_LABEL, off: GO_ON_OFF_LABEL, again: "Try again" } as const;

/** The turn that failed, with the one thing to decide about it. */
function Stopped({ termId, goOn }: { termId: string; goOn: TermGoOn }): ReactElement | null {
  const { busy, set } = useGoOnSwitch(termId);
  const note = stopNote(goOn, useNowTick());
  const noteId = useId();
  if (note === null) return null;
  const { offer } = note;
  return (
    <div className="kb-whendone__mark" data-testid="term-stopped">
      <p className="kb-whendone__note kb-whendone__note--stop" id={noteId} role="status">
        {note.text}
      </p>
      {offer === null ? null : (
        <button
          type="button"
          className="kb-whendone__btn"
          data-testid={`go-on-${offer}`}
          aria-disabled={busy}
          aria-describedby={noteId}
          title={GO_ON_TITLE}
          onClick={() => {
            if (!busy) void set(offer !== "off");
          }}
        >
          {OFFERS[offer]}
        </button>
      )}
    </div>
  );
}

export interface WhenDoneBarProps {
  termId: string;
  /** How many the terminal's row in the list counts. */
  count: number | undefined;
  /** `go_on` of its row. */
  goOn?: TermGoOn | undefined;
  /** `foot`: a row above a composer. `over`: a chip over the top corner of the pane, which it takes no room from. */
  place: "foot" | "over";
}

/** The turn that failed and the messages that wait for this terminal, the next one first. Nothing without either. */
export function WhenDoneBar({ termId, count = 0, goOn, place }: WhenDoneBarProps): ReactElement | null {
  const marked = useMarked(count > 0);
  const [all, setAll] = useState(false);
  const mine = marked.filter((m) => m.item.when_done?.term_id === termId);
  const stopped = goOn?.stop === undefined ? null : goOn;
  if (mine.length === 0 && stopped === null) return null;
  return (
    <section
      className={`kb-whendone kb-whendone--${place}`}
      aria-label={mine.length === 0 ? "The turn failed" : "Messages that wait"}
      data-testid="when-done"
    >
      <div className="kb-whendone__box">
        <Icon.Clock className="kb-whendone__icon" aria-hidden="true" width={14} height={14} />
        <div className="kb-whendone__col">
          {stopped === null ? null : <Stopped termId={termId} goOn={stopped} />}
          {mine.length > 0 ? <Rows items={all ? mine : mine.slice(0, 1)} /> : null}
        </div>
        {mine.length > 1 ? (
          <button type="button" className="kb-whendone__btn" data-testid="when-done-all" aria-expanded={all} onClick={() => setAll(!all)}>
            {all ? "Show one" : `Show all ${mine.length}`}
          </button>
        ) : null}
      </div>
    </section>
  );
}

/** The messages of any terminal that did not go, also of one that is closed. */
export function useNotSent(): readonly MarkedPrompt[] {
  return useMarked(true).filter(needsLook);
}

export function WhenDoneNotSent(): ReactElement | null {
  const items = useNotSent();
  const headId = useId();
  if (items.length === 0) return null;
  return (
    <section className="kb-whendone kb-whendone--page" aria-labelledby={headId} data-testid="when-done-not-sent">
      <h2 className="kb-whendone__head" id={headId}>
        Messages that did not go by themselves
      </h2>
      <Rows items={items} />
    </section>
  );
}
