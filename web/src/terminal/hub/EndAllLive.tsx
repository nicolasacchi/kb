import { useRef, useState, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { killTerm } from "../../api/terms";
import { useConfirm } from "../../components/ConfirmProvider";
import { toast } from "../../lib/toast";
import { unsavedNote } from "../../lib/unsaved";
import { isEndedRow } from "./hubActions";
import type { HubRow } from "./termHub";
import "./endAllLive.css";

/** The token the confirm asks for. */
export const END_ALL_TOKEN = "END";

/** Live terminal ids of the given (already filtered) rows, in input order. */
export function endAllTargets(rows: readonly HubRow[]): string[] {
  return rows.filter((r) => !isEndedRow(r)).map((r) => r.term.id);
}

export type EndAllLiveProps = {
  /** The rows of the CURRENT filtered view; rows hidden by a filter are never passed. */
  rows: HubRow[];
  admitted: boolean;
  onDone: () => void;
  /** True when a filter is active (only changes the caption wording). */
  filtered?: boolean;
  /**
   * `bar` (default): the in-flow desktop button. `item` (PHUIHUB): a row of the phone hub
   * menu sheet carrying the live count; `onActivate` runs first (the sheet closes), then
   * the same typed-token confirm.
   */
  variant?: "bar" | "item";
  onActivate?: () => void;
};

/** Hub bulk action: end every live terminal in the filtered view, one typed-token confirm. */
export function EndAllLive({
  rows,
  admitted,
  onDone,
  filtered = false,
  variant = "bar",
  onActivate,
}: EndAllLiveProps): ReactElement {
  const confirm = useConfirm();
  const [running, setRunning] = useState(false);
  const guard = useRef(false);
  const count = endAllTargets(rows).length;
  const caption = !admitted
    ? "Terminals are not enabled for this caller."
    : count === 0
      ? filtered
        ? "Nothing live in this filtered view."
        : "Nothing live in this view."
      : null;
  const disabled = caption !== null || running;

  const run = async (): Promise<void> => {
    if (guard.current || !admitted) return;
    const targets = endAllTargets(rows);
    const n = targets.length;
    if (n === 0) return;
    guard.current = true;
    setRunning(true);
    try {
      const noun = `terminal${n === 1 ? "" : "s"}`;
      const lost = rows.filter((r) => targets.includes(r.term.id) && unsavedNote(r.live?.status?.save) !== null);
      const unsaved =
        lost.length === 0 ? "" : ` Not saved, so what was said last is lost: ${lost.map((r) => r.title).join(", ")}.`;
      const ok = await confirm({
        title: `End ${n} ${noun}`,
        body: `Type ${END_ALL_TOKEN} to confirm. This stops ${n} running ${noun} in this view; the processes cannot be reopened. Terminals hidden by the filter are not touched.${unsaved}`,
        confirmLabel: `End ${n} ${noun}`,
        danger: true,
        expectedToken: END_ALL_TOKEN,
      });
      if (!ok) return;
      const failed: string[] = [];
      let firstErr = "";
      for (const id of targets) {
        try {
          await killTerm(id);
        } catch (e) {
          failed.push(id);
          if (firstErr === "" && e instanceof Error) firstErr = e.message;
        }
      }
      onDone();
      if (failed.length === 0) toast.ok(`Ended ${n} of ${n}`);
      else
        toast.err(
          `Ended ${n - failed.length} of ${n}; ${failed.length} failed: ${failed.join(", ")}${firstErr ? ` (${firstErr})` : ""}`,
        );
    } finally {
      guard.current = false;
      setRunning(false);
    }
  };

  if (variant === "item") {
    return (
      <div className="kb-hub__endall-item">
        <button
          type="button"
          className="kb-hubsheet__item kb-hubsheet__item--warn"
          data-testid="hub-end-all"
          disabled={disabled}
          aria-describedby={caption !== null ? "hub-end-all-caption" : undefined}
          onClick={() => {
            onActivate?.();
            void run();
          }}
        >
          <Icon.Stop aria-hidden="true" />
          <span>End all live ({count})</span>
        </button>
        {caption !== null && (
          <span id="hub-end-all-caption" className="kb-hub__endall-caption" data-testid="hub-end-all-caption">
            {caption}
          </span>
        )}
      </div>
    );
  }

  return (
    <div className="kb-hub__endall-wrap">
      <button
        type="button"
        className="kb-hub__endall"
        data-testid="hub-end-all"
        disabled={disabled}
        aria-describedby={caption !== null ? "hub-end-all-caption" : undefined}
        onClick={() => void run()}
      >
        End all live
      </button>
      {caption !== null && (
        <span id="hub-end-all-caption" className="kb-hub__endall-caption" data-testid="hub-end-all-caption">
          {caption}
        </span>
      )}
    </div>
  );
}
