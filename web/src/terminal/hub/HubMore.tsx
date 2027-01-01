// ELSEWHERE — the ways from the Terminals page to what is not a terminal: the boards and Dispatch. What waits for an
// answer stands in one line under the title, only while something does; the two pages themselves are behind "...", a
// small menu on a computer and two rows of the More sheet on a phone. Dispatch is offered only when it is on.

import type { ReactElement } from "react";
import { Link, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { useDispatchEnabled, usePendingCount } from "../../hooks/useDispatch";
import { useNowTick } from "../../hooks/useNowTick";
import { useSlatesAttention } from "../../hooks/useSlates";
import { boardHref } from "../../lib/dispatchBoard";
import { questionsText } from "./boards";
import "./hubActions.css";

const BOARDS = "Boards";
const BEFORE_OFF = "Before you switch off";
const BEFORE_OFF_PATH = "/terminals/_before-off";

/** The questions on every board, and the acts of Dispatch that wait for a decision. Nothing when neither has one. */
export function HubAsks(): ReactElement | null {
  const questions = useSlatesAttention();
  const acts = usePendingCount(useDispatchEnabled(), useNowTick(15_000));
  if (questions === 0 && acts === 0) return null;
  return (
    <p className="kb-hub__asks" data-testid="hub-asks">
      {questions > 0 ? (
        <Link to="/slates" data-testid="hub-questions">
          {questionsText(questions)}
        </Link>
      ) : null}
      {acts > 0 ? (
        <Link to={boardHref({ pending: true })} data-testid="hub-to-decide" title="What one session asked to send to another waits for your decision">
          {acts} to decide
        </Link>
      ) : null}
    </p>
  );
}

export function HubMore(): ReactElement {
  const navigate = useNavigate();
  const dispatch = useDispatchEnabled();
  const items: MenuItem[] = [
    { id: "before-off", label: BEFORE_OFF, icon: <Icon.Stop aria-hidden="true" />, attrs: { "data-testid": "hub-before-off" }, onSelect: () => navigate(BEFORE_OFF_PATH) },
    { id: "boards", label: BOARDS, icon: <Icon.Slate aria-hidden="true" />, attrs: { "data-testid": "hub-boards" }, onSelect: () => navigate("/slates") },
  ];
  if (dispatch) {
    items.push({
      id: "dispatch",
      label: "Dispatch",
      icon: <Icon.Send aria-hidden="true" />,
      attrs: { "data-testid": "hub-dispatch" },
      onSelect: () => navigate("/dispatch"),
    });
  }
  return (
    <span className="kb-hub__more">
      <Menu
        align="end"
        trigger={{ label: "More", icon: <Icon.More aria-hidden="true" />, className: "kb-hubact__btn", testId: "hub-more" }}
        items={items}
      />
    </span>
  );
}

/** The same two in the phone's More sheet. */
export function MoreItems({ leave }: { leave: (then: () => void) => void }): ReactElement {
  const navigate = useNavigate();
  const dispatch = useDispatchEnabled();
  return (
    <>
      <button type="button" className="kb-hubsheet__item" data-testid="hub-before-off" onClick={() => leave(() => void navigate(BEFORE_OFF_PATH))}>
        <Icon.Stop aria-hidden="true" />
        <span>{BEFORE_OFF}</span>
      </button>
      <button type="button" className="kb-hubsheet__item" data-testid="hub-boards" onClick={() => leave(() => void navigate("/slates"))}>
        <Icon.Slate aria-hidden="true" />
        <span>{BOARDS}</span>
      </button>
      {dispatch ? (
        <button type="button" className="kb-hubsheet__item" data-testid="hub-dispatch" onClick={() => leave(() => void navigate("/dispatch"))}>
          <Icon.Send aria-hidden="true" />
          <span>Dispatch</span>
        </button>
      ) : null}
    </>
  );
}
