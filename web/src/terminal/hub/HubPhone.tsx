// PHUIHUB — the phone-only pieces of the Terminals hub: the header More sheet
// (the terminal count against the cap, Send to several, Put on the phone, and End all live) and the New session
// floating button. Nothing here renders on desktop; the page picks them with its
// own phone gate, and every handler is the one the desktop controls already use.

import type { ReactElement, Ref } from "react";
import { Icon } from "@kb/ui/icons";
import { CompareItem } from "../compare/CompareDoor";
import { IdeasItem } from "../ideas/IdeasDoor";
import { canChoose } from "../many/manyModel";
import { openMany } from "../many/manyStore";
import { EndAllLive } from "./EndAllLive";
import { HubSheet } from "./HubSheet";
import { MoreItems } from "./HubMore";
import { PhoneItem } from "./PutOnPhone";
import { useAtCap } from "./TermLimitNote";
import type { HubRow } from "./termHub";
import "./hubActions.css";

export function HubMenuSheet({
  rows,
  filtered,
  onDone,
  onClose,
}: {
  /** The rows of the CURRENT filtered view (End all live never reaches a hidden row). */
  rows: HubRow[];
  filtered: boolean;
  onDone: () => void;
  onClose: () => void;
}): ReactElement {
  const { limit, atCap } = useAtCap();
  return (
    <HubSheet title="Terminals menu" titleHidden id="kb-hub-menu-sheet" onClose={onClose}>
      {({ dismiss }) => (
        <div className="kb-hubsheet" role="group" aria-label="Terminals menu" data-testid="hub-menu-sheet">
          {limit !== null ? (
            <p
              className={`kb-hubsheet__head${atCap ? " is-warn" : ""}`}
              data-testid="hub-menu-head"
              role={atCap ? "status" : undefined}
            >
              {limit.live} of {limit.max} terminals
            </p>
          ) : null}
          {rows.some(canChoose) ? (
            <button type="button" className="kb-hubsheet__item" data-testid="many-open" onClick={() => dismiss(openMany)}>
              <Icon.Send aria-hidden="true" />
              <span>Send to several</span>
            </button>
          ) : null}
          <IdeasItem leave={dismiss} />
          <CompareItem leave={dismiss} />
          <PhoneItem leave={dismiss} />
          <MoreItems leave={dismiss} />
          <EndAllLive rows={rows} admitted filtered={filtered} onDone={onDone} variant="item" onActivate={() => dismiss()} />
        </div>
      )}
    </HubSheet>
  );
}

/** The New session button: 56 px, bottom right; extended with its label while the list is short. */
export function HubFab({
  extended,
  hidden,
  onClick,
  innerRef,
}: {
  extended: boolean;
  hidden: boolean;
  onClick: () => void;
  innerRef: Ref<HTMLButtonElement>;
}): ReactElement {
  return (
    <button
      ref={innerRef}
      type="button"
      className={`kb-hub__new kb-hub__fab${extended ? " kb-hub__fab--extended" : ""}`}
      data-testid="hub-new"
      aria-label="New session"
      title="New session"
      hidden={hidden}
      onClick={onClick}
    >
      <Icon.Plus aria-hidden="true" />
      {extended ? <span>New session</span> : null}
    </button>
  );
}
