// RAILKNOW — one memory row (injected, written or a search hit). Every string
// is a React text node: titles and summaries are memory text, never markup.

import { useEffect, useRef, useState, type ReactElement } from "react";
import { useConfirmOptional } from "../../../components/ConfirmProvider";
import { toast } from "../../../lib/toast";
import { DriveError, sendText } from "../../phone/driveApi";
import { useDraft, useSending } from "../../drafts";
import { useTermRail } from "../context";
import { FlagForm } from "./FlagForm";
import { flagKey, useFlagStore, type FlagStore } from "./flagStore";
import { KnowledgeWriteError, flagMemory } from "./knowledgeWrite";
import { flattenRef, openHref, rankLabel, rowTitle, type MemoryRowData } from "./knowledgeRows";

const NEVER_CONFIRM = async (): Promise<boolean> => false;

export function MemoryRow({ row, flags }: { row: MemoryRowData; flags?: FlagStore }): ReactElement {
  const { termId, harness, onPasted } = useTermRail();
  const realConfirm = useConfirmOptional();
  const confirm = realConfirm ?? NEVER_CONFIRM;
  const [busy, setBusy] = useState(false);
  const href = openHref(row);
  const title = rowTitle(row);
  // The tab's shared store when given (so every lane agrees); a private one otherwise.
  const own = useFlagStore();
  const store = flags ?? own;
  const key = flagKey(row.kb, row.id);
  const [reason, setReason] = useDraft(termId, `flag ${key}`);
  const [flagging, setFlagging] = useSending(termId, `flag ${key}`);
  // "opened" by the reader just now takes the focus; "back" is a form that came back with its text and does not.
  const [form, setForm] = useState<"opened" | "back" | null>(reason === "" ? null : "back");
  const flagged = store.has(key);
  // The same memory may stand in two lanes: flagged in one, the other's form goes too.
  const flagOpen = form !== null && !flagged;
  const dropForm = (): void => {
    setForm(null);
    setReason("");
  };
  const [focusChip, setFocusChip] = useState(false);
  const flagBtn = useRef<HTMLButtonElement>(null);
  const chip = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    // After a successful flag the form (and its focused input) is gone: land on the chip.
    if (focusChip && flagged) {
      chip.current?.focus();
      setFocusChip(false);
    }
  }, [focusChip, flagged]);
  const canFlag = row.kb !== "" && row.id !== "";

  const closeFlag = (): void => {
    dropForm();
    // The form unmounts; hand focus back to the control that opened it.
    flagBtn.current?.focus();
  };
  const flaggedDone = (): void => {
    store.add(key);
    dropForm();
    setFocusChip(true);
  };
  const onFlag = async (reason: string): Promise<void> => {
    setFlagging(true);
    try {
      await flagMemory(row.kb, row.id, reason);
      toast.ok("Memory flagged");
      flaggedDone();
    } catch (e) {
      if (e instanceof KnowledgeWriteError && e.code === "already-flagged") {
        toast.info("Already flagged");
        flaggedDone();
      } else toast.err(e instanceof Error ? e.message : "Could not flag the memory");
    } finally {
      setFlagging(false);
    }
  };

  const onPaste = async (): Promise<void> => {
    if (busy || termId === "") return;
    setBusy(true);
    try {
      // Paste only: `enter` is never true in this tab.
      const res = await sendText({ termId, harness, viewer: null, confirm }, flattenRef(row), { enter: false });
      if (res.kind === "sent") {
        toast.ok("Pasted without Enter");
        // PHONEMIN: a successful paste collapses the phone sheet (absent on desktop).
        onPasted?.();
      }
      // An operator cancel is silent; a missing confirm host is not.
      else if (res.kind === "declined" && !realConfirm) toast.err("Paste needs a confirmation that is unavailable here");
    } catch (e) {
      toast.err(e instanceof DriveError ? e.detail : e instanceof Error ? e.message : "Paste failed");
    } finally {
      setBusy(false);
    }
  };

  return (
    <li className="kb-knowrail__row" data-testid="kn-row" data-kb={row.kb} data-id={row.id}>
      <div className="kb-knowrail__rowhead">
        {row.showRank ? (
          <span className="kb-knowrail__chip" data-testid="kn-rank">
            {rankLabel(row.pos)}
          </span>
        ) : null}
        {flagged ? (
          <span ref={chip} tabIndex={-1} className="kb-knowrail__chip" data-testid="kn-flagged">
            Flagged
          </span>
        ) : null}
        {row.used ? (
          <span className="kb-knowrail__chip" data-testid="kn-used">
            referenced later
          </span>
        ) : null}
      </div>
      <p className="kb-knowrail__title" data-testid="kn-title">
        {title}
      </p>
      {row.summary ? <p className="kb-knowrail__summary">{row.summary}</p> : null}
      <div className="kb-knowrail__tools">
        {href ? (
          <a
            className="kb-knowrail__btn"
            data-testid="kn-open"
            href={href}
            target="_blank"
            rel="noreferrer"
            aria-label={`Open ${title} in kb`}
          >
            Open in kb
          </a>
        ) : null}
        <button
          type="button"
          className="kb-knowrail__btn"
          data-testid="kn-paste"
          disabled={busy}
          aria-label={`Paste reference to ${title} into the terminal`}
          onClick={() => void onPaste()}
        >
          Paste reference
        </button>
        {canFlag ? (
          // Stays mounted once flagged (aria-disabled, not disabled) so focus has a home.
          <button
            ref={flagBtn}
            type="button"
            className="kb-knowrail__btn"
            data-testid="kn-flag"
            aria-expanded={flagOpen}
            aria-disabled={flagged || undefined}
            aria-label={flagged ? `${title} is flagged` : `Flag ${title} as wrong or outdated`}
            onClick={() => {
              if (flagged) return;
              if (flagOpen) dropForm();
              else setForm("opened");
            }}
          >
            {flagged ? "Flagged" : "Flag"}
          </button>
        ) : null}
      </div>
      {flagOpen ? (
        <FlagForm
          title={title}
          reason={reason}
          onReason={setReason}
          busy={flagging}
          takeFocus={form === "opened"}
          onSubmit={(why) => void onFlag(why)}
          onCancel={closeFlag}
        />
      ) : null}
    </li>
  );
}
