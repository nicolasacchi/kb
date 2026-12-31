// One terminal on the To review page: what it is, what its agent said (ReviewAnswer), and the answer to it. The reply
// is the phone's composer (`phone/Composer.tsx`) as it stands under a conversation without its terminal, so its
// guards, its refusals, the order of what is typed and the kept draft are that one's. A reply that did not go stays
// here with the reason.

import { useCallback, useId, useMemo, useRef, useState, type CSSProperties, type ReactElement } from "react";
import { Link, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { useConfirm } from "../../components/ConfirmProvider";
import { relativeAge } from "../../lib/time";
import { toast } from "../../lib/toast";
import { rememberReader } from "../convview/readerMemory";
import { askFocus, focusOnOpen } from "../focusIntent";
import { agentName } from "../harnessCaps";
import { RunBadge } from "../hub/RunBadge";
import { buildHubUrl, FROM_HUB_STATE } from "../hub/termHub";
import { chooseView } from "../openAs";
import { Composer, type ComposerHandle } from "../phone/Composer";
import type { Drive } from "../phone/driveApi";
import { leaveInPrompt, openedWith } from "../phone/openWith";
import { useKeepPoints } from "../ideas/useIdeas";
import { useHoldUntilDone } from "../prompts/whenDone";
import { WhenDoneBar } from "../prompts/WhenDoneBar";
import { PullList } from "../pulls/Pulls";
import { Told } from "../told/Told";
import { ReviewAnswer, type ReviewAnswerProps } from "./ReviewAnswer";
import type { ReviewItem } from "./reviewModel";
import "../phone/drive.css";

export interface ReviewCardProps extends Pick<ReviewAnswerProps, "now" | "phone" | "load" | "onNear" | "onRead" | "onFold"> {
  item: ReviewItem;
  look: CSSProperties;
  /** The operator has read it. `replied`: and answered it. */
  onSeen: (item: ReviewItem, replied: boolean) => void;
  /** The card has the keyboard, or has it no more. */
  onKeyboard: (termId: string, here: boolean) => void;
}

export function ReviewCard({ item, look, now, phone, load, onNear, onRead, onFold, onSeen, onKeyboard }: ReviewCardProps): ReactElement {
  const { row, sid, finished } = item;
  const { term, title } = row;
  const { id, harness } = term;
  const headId = useId();
  const navigate = useNavigate();
  const confirm = useConfirm();
  const drive = useMemo<Drive>(() => ({ termId: id, harness, viewer: null, confirm }), [id, harness, confirm]);
  const hold = useHoldUntilDone({ termId: id, harness, cwd: term.cwd, project: term.project_slug, live: row.live, bracketPaste: term.bracket_paste_flag });
  const [caption, setCaption] = useState<string | null>(null);
  const composer = useRef<ComposerHandle | null>(null);
  const write = useCallback((text: string): void => {
    composer.current?.insert(text);
    composer.current?.focus();
  }, []);
  const keep = useKeepPoints(term.cwd, term.project, harness, sid);
  const age = relativeAge(finished, now);
  // A card with the keyboard in it stays while its agent goes on: nobody is typed away from.
  const again = row.run !== "idle";

  const openWith = useCallback(
    (text: string): void => {
      chooseView(id, "terminal");
      rememberReader(id, false);
      askFocus(id);
      void navigate(buildHubUrl({ id }), { state: FROM_HUB_STATE });
      toast.info(openedWith(text));
      leaveInPrompt(drive, text);
    },
    [id, drive, navigate],
  );

  return (
    <article
      className="kb-review__card"
      data-review-card={id}
      data-testid="review-card"
      data-term={id}
      aria-labelledby={headId}
      onFocus={() => onKeyboard(id, true)}
      onBlur={(e) => {
        // The window lost the keyboard, not the card: what had it has it still.
        if (e.currentTarget.contains(e.relatedTarget) || e.currentTarget.contains(document.activeElement)) return;
        onKeyboard(id, false);
      }}
    >
      <header className="kb-review__head">
        <h2 className="kb-review__name" id={headId} dir="auto">
          {title}
        </h2>
        <Told live={row.live} sid={sid} now={now} whole />
        <p className="kb-review__facts" data-testid="review-facts">
          <span dir="auto">{row.project}</span>
          {harness !== "" ? <span>{harness}</span> : null}
          <span>{age === "" || age === "now" ? "finished just now" : `finished ${age} ago`}</span>
          {again ? <RunBadge run={row.run} since={row.activity.since} now={now} /> : null}
        </p>
        <PullList row={row} now={now} />
      </header>
      <ReviewAnswer
        // Another end of a turn is another text, read afresh; the message being written stays.
        key={item.key}
        itemKey={item.key}
        termId={id}
        sid={sid}
        harness={harness}
        cwd={term.cwd}
        live={row.live}
        finished={finished}
        name={title}
        now={now}
        phone={phone}
        load={load}
        look={look}
        onNear={onNear}
        onRead={onRead}
        onFold={onFold}
        onWrite={write}
        onKeep={keep}
      />
      <div className="kb-drive kb-review__reply">
        <WhenDoneBar termId={id} count={term.when_done} place="foot" />
        <Composer
          drive={drive}
          bracketPaste={term.bracket_paste_flag}
          blocked={row.run === "needs"}
          bound
          caption={caption}
          onCaption={setCaption}
          onFailed={setCaption}
          onSent={(entered) => {
            // Without its Enter the text waits in the terminal's prompt: that is no answer yet, and the caption says so.
            if (entered) onSeen(item, true);
          }}
          openWith={openWith}
          enterSends={!phone}
          hold={hold}
          handleRef={composer}
          label={`Reply to ${agentName(harness)} in ${title}`}
        />
      </div>
      <div className="kb-review__acts">
        <button type="button" className="kb-review__btn" data-testid="review-seen" data-review-seen="" aria-label={`Seen, ${title}`} title="Take it off this page without an answer" onClick={() => onSeen(item, false)}>
          <Icon.Check aria-hidden="true" />
          Seen
        </button>
        <Link className="kb-review__btn" data-testid="review-open" to={buildHubUrl({ id })} state={FROM_HUB_STATE} aria-label={`Open ${title}`} title="Open the terminal" onClick={(e) => focusOnOpen(e, id)}>
          <Icon.Terminal aria-hidden="true" />
          Open
        </Link>
      </div>
    </article>
  );
}
