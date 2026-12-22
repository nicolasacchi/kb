// SUBAGTURNS - one subagent's own conversation, read in place under its card in the subagent strip.
//
// The turns are drawn by the main list itself (ConvViewList and its rows), so a subagent reads like
// the conversation above it: the same prose, thinking, tool lines and folds, under the same kind
// and fold-work preferences. It is a reading surface only. Every context through which the main
// view makes a row interactive is replaced here, for the whole subtree:
//   - ConvRunContext is null, so no code block offers Run: the commands are the subagent's own,
//     never ones handed to the operator.
//   - ConvProvisionalContext is null: there is no live tail and no turn in progress.
//   - ConvHighlightContext is the empty highlight: the view's find marks and opens nothing here.
//   - ConvFullContext is THIS subagent's loader, so "Show full result" reads the subagent's turn
//     and never the main conversation's turn that has the same ordinal.
// The phone flag is the one context that passes through; it only picks the layout. The list's place
// and end reports go nowhere: nothing is remembered and nothing follows a tail.

import { useCallback, useMemo, useState, type CSSProperties, type ReactElement } from "react";
import { useSubagentTurns } from "../../hooks/useSubagentTurns";
import { TERM_FONT_FAMILY } from "../fonts";
import { ConvRunContext } from "./ConvRun";
import { ConvHighlightContext, NO_HIGHLIGHT } from "./ConvText";
import { ConvFullContext } from "./ConvToolLine";
import { ConvViewList } from "./ConvViewList";
import { groupTurns } from "./convKinds";
import type { LinkCtx } from "./convLinks";
import { statesFromPrefs } from "./convState";
import { useConvViewPrefs } from "./convViewPrefs";
import { heldCount, loadedFrom } from "./mergeTurns";
import { ConvProvisionalContext } from "./tailContext";

export const SUBAGENT_TURNS_LOADING = "Loading turns...";
export const SUBAGENT_TURNS_FAILED = "Could not load this subagent's turns.";
export const SUBAGENT_TURNS_NOT_FOUND = "This subagent's turns were not found.";
export const SUBAGENT_TURNS_UNAVAILABLE = "This subagent's transcript is not in the capture.";
export const SUBAGENT_TURNS_TRUNCATED = "The middle of this transcript was cut when it was captured.";
export const SUBAGENT_TURNS_EMPTY = "This subagent has no turns.";

export interface ConvSubagentTurnsProps {
  /** The id the card's toggle names in `aria-controls`. */
  id: string;
  /** The session whose capture holds the transcript: this session for a sidecar, else the subagent's own. */
  sessionId: string;
  /** The sidecar's `agent_id`; null when the subagent is a session of its own. */
  agent: string | null;
  /** The card's name, for the region's label. */
  name: string;
  linkCtx: LinkCtx;
  /** Names the agent in the copy tooltip, as in the main list. */
  harness?: string;
}

// The strip is drawn in the UI face; the turns wear the terminal's, as the main list does.
const FACE: CSSProperties = { fontFamily: TERM_FONT_FAMILY };

const nowhere = (): void => undefined;

/** One plain line of the area: a state, or the note above the turns. */
function Line({ kind, text }: { kind: string; text: string }): ReactElement {
  return (
    <p className="kb-convview__note kb-convsub__line" data-testid={`convview-subagent-turns-${kind}`}>
      {text}
    </p>
  );
}

/** Mounted only while its card's toggle is open, so the turns are asked for on demand. */
export function ConvSubagentTurns({ id, sessionId, agent, name, linkCtx, harness }: ConvSubagentTurnsProps): ReactElement {
  const { value, loading, failed, loadOlder, loadFull } = useSubagentTurns(sessionId, agent, true);
  const stored = useConvViewPrefs();
  const states = useMemo(() => statesFromPrefs(stored.kinds), [stored.kinds]);
  const grouped = useMemo(() => groupTurns((value?.windows ?? []).flatMap((w) => w.turns)), [value]);
  // A subagent that is a session of its own: its own id is the one that stays plain text.
  const ctx = useMemo<LinkCtx>(() => (agent === null ? { ...linkCtx, sid: sessionId } : linkCtx), [linkCtx, agent, sessionId]);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const onLoadOlder = useCallback((): void => {
    setLoadingOlder(true);
    void loadOlder()
      .catch(() => undefined)
      .finally(() => setLoadingOlder(false));
  }, [loadOlder]);

  let body: ReactElement | null = null;
  if (value === undefined) {
    if (failed) body = <Line kind="error" text={SUBAGENT_TURNS_FAILED} />;
    else if (loading) body = <Line kind="loading" text={SUBAGENT_TURNS_LOADING} />;
  } else if (!value.found) {
    body = <Line kind="error" text={SUBAGENT_TURNS_NOT_FOUND} />;
  } else if (!value.available) {
    body = <Line kind="unavailable" text={SUBAGENT_TURNS_UNAVAILABLE} />;
  } else {
    const from = loadedFrom(value);
    body = (
      <>
        {value.truncated ? <Line kind="truncated" text={SUBAGENT_TURNS_TRUNCATED} /> : null}
        {value.total === 0 ? (
          <Line kind="empty" text={SUBAGENT_TURNS_EMPTY} />
        ) : (
          <ConvViewList
            blocks={grouped.blocks}
            hiddenSubagent={grouped.hiddenSubagentTurns}
            visibleCount={grouped.visibleTurns}
            total={value.total}
            canLoadOlder={from !== undefined && from > 0 && heldCount(value) < value.total}
            loadingOlder={loadingOlder}
            onLoadOlder={onLoadOlder}
            states={states}
            linkCtx={ctx}
            presumed={false}
            place={null}
            onPlace={nowhere}
            onAtEnd={nowhere}
            harness={harness}
            foldWork={stored.foldWork}
          />
        )}
      </>
    );
  }

  return (
    <div
      className="kb-convsub__turns"
      id={id}
      data-testid="convview-subagent-turns"
      role="group"
      aria-label={`Turns of ${name}`}
      style={FACE}
    >
      <ConvRunContext.Provider value={null}>
        <ConvProvisionalContext.Provider value={null}>
          <ConvHighlightContext.Provider value={NO_HIGHLIGHT}>
            <ConvFullContext.Provider value={loadFull}>{body}</ConvFullContext.Provider>
          </ConvHighlightContext.Provider>
        </ConvProvisionalContext.Provider>
      </ConvRunContext.Provider>
    </div>
  );
}
