// GSPA2 — one open drop: WHO filed it, WHAT it says, and the two ways to DECIDE.
//
// The operator decides on what is ON SCREEN. The body shown is a copy taken when the drop was opened; a refresh of
// the list or an event never replaces it. If the daemon later reports another text, the panel says "This drop
// changed" with a reload control and goes on showing the old one. Promote sends the `sha256` that came with the
// body on screen, and a 412 (the text is no longer what was shown) decides nothing: the drop is read again and the
// operator looks again. No corpus is chosen for the operator, except one that holds an unfinished promote of this
// very text, which is locked.
//
// Every guest-written string (title, note, tags, body) is drawn as quoted plain text (`GuestText`) or as the
// verbatim source in a `<pre>` with control and bidi characters made visible. The one exception is the Preview,
// which is the app's Markdown renderer with raw HTML, images and links switched off. None of it goes into a
// `title`, an `aria-label`, the document title, a toast, a URL or storage.

import { useEffect, useId, useState } from "react";
import { GuestApiError, DROP_BODY_CHANGED_TYPE, promoteGuestDrop, rejectGuestDrop, type GuestDrop, type GuestDropDetail } from "../../api/guest";
import type { GuestActions } from "../../hooks/useGuestActions";
import { useGuestDropDetail } from "../../hooks/useGuestDrops";
import {
  agoText,
  bytesText,
  cleanBody,
  cleanText,
  dateText,
  DROP_CHANGED_TEXT,
  DROP_TEXT_HIDDEN_TEXT,
  dropAudienceLine,
  dropFolderLine,
  dropKeyNote,
  LOCKED_GONE_TEXT,
  NOT_ADMITTED_PROMOTE_TEXT,
  parseDropTags,
  PROMOTE_CONSEQUENCE_TEXT,
  REJECT_REASON_CAPTION,
  unfinishedText,
} from "../../lib/guestBoard";
import { useConfirm } from "../ConfirmProvider";
import { GuestText } from "./GuestText";
import { PreviewPane } from "./preview/PreviewPane";

/** What the operator did to a drop on this page (the Waiting block shows it where the row was). */
export type DropOutcome = { kind: "promoted"; kb: string; rel: string; id: string } | { kind: "rejected" };

export interface DropPanelProps {
  drop: GuestDrop;
  admitted: boolean;
  actions: GuestActions;
  now: number;
  onDecided: (id: string, outcome: DropOutcome) => void;
}

export function DropPanel({ drop, admitted, actions, now, onDecided }: DropPanelProps) {
  const base = useId();
  const confirm = useConfirm();
  const read = useGuestDropDetail(drop.id);
  const latest = read.detail;
  // The copy on screen. Taken from the first answer; replaced only by the operator's own reload or a 412.
  const [shown, setShown] = useState<GuestDropDetail | null>(null);
  const [view, setView] = useState<"source" | "preview">("source");
  const [picked, setPicked] = useState("");
  const [tagsText, setTagsText] = useState("");
  const [rejecting, setRejecting] = useState(false);
  const [reason, setReason] = useState("");
  const [confirming, setConfirming] = useState(false);

  useEffect(() => {
    if (shown === null && latest !== null) setShown(latest);
  }, [shown, latest]);

  const key = `promote:${drop.id}`;
  const busy = actions.busy(key) || confirming;
  const err = actions.error(key);

  if (shown === null) {
    if (read.status === "error") {
      return (
        <div className="kb-guests__drop" data-testid="guests-drop-panel" data-drop-id={drop.id}>
          <p className="kb-guests__err" role="alert">
            Could not read the drop: {read.error}{" "}
            <button type="button" className="kb-guests__btn" onClick={() => void read.reread()}>
              Try again
            </button>
          </p>
        </div>
      );
    }
    if (read.status === "off" || read.status === "denied") {
      return (
        <div className="kb-guests__drop" data-testid="guests-drop-panel" data-drop-id={drop.id}>
          <p className="kb-guests__quiet">The daemon would not show this drop to this browser.</p>
        </div>
      );
    }
    return (
      <div className="kb-guests__drop" data-testid="guests-drop-panel" data-drop-id={drop.id}>
        <p className="kb-guests__quiet">Reading the drop.</p>
      </div>
    );
  }

  const d = shown;
  // An unfinished promote that appears (or moves) while the panel is open is a change too: what Reject and the
  // picker may do depends on it.
  const changed =
    latest !== null &&
    (latest.sha256 !== d.sha256 ||
      latest.state !== d.state ||
      latest.unfinished_promote?.kb !== d.unfinished_promote?.kb ||
      latest.unfinished_promote?.rel !== d.unfinished_promote?.rel);
  const pending = d.state === "pending";
  const body = d.body;
  const title = d.title;
  const textShown = body !== undefined && title !== undefined;
  const targets = d.promote_targets;
  const unfinished = d.unfinished_promote;
  const lockedKb = unfinished?.kb;
  const effective = lockedKb ?? picked;
  const chosen = targets.find((t) => t.kb === effective);
  const tags = parseDropTags(tagsText);
  const keyNote = dropKeyNote(d.grant_state);
  const audience = chosen ? dropAudienceLine(chosen.readable_by) : null;
  const promoteDisabled = !admitted || busy || !pending || !textShown || chosen === undefined || tags.tooMany;
  const rejectDisabled = busy || !pending || unfinished !== undefined;
  // The corpus an unfinished promote went to is no longer one the daemon offers: nothing here can finish it.
  const lockedGone = lockedKb !== undefined && !targets.some((t) => t.kb === lockedKb);

  const reload = async () => {
    const fresh = latest ?? (await read.reread());
    if (fresh !== null) setShown(fresh);
  };

  const onPromote = async () => {
    if (chosen === undefined || title === undefined || body === undefined || !admitted || busy) return;
    // What the operator looked at: the hash, the title and the corpus are all taken HERE, before anything async.
    const sha256 = d.sha256;
    const kb = chosen.kb;
    const sentTags = tags.tags;
    setConfirming(true);
    let go = false;
    try {
      go = await confirm({
        title: "Promote this drop?",
        confirmLabel: "Promote",
        danger: false,
        body: (
          <div data-testid="guests-promote-confirm">
            <p className="kb-guests__line">
              Drop: <GuestText text={title} />
            </p>
            <p className="kb-guests__line">
              Corpus: <span className="kb-guests__mono">{cleanText(chosen.kb)}</span>
            </p>
            <p className="kb-guests__line">
              Folder: <span className="kb-guests__mono">{cleanText(chosen.capture_dir)}</span>
            </p>
            {audience !== null && (
              <p className="kb-guests__line kb-guests__warn" data-testid="guests-confirm-audience">
                {audience}
              </p>
            )}
            <p className="kb-guests__line">{PROMOTE_CONSEQUENCE_TEXT}</p>
          </div>
        ),
      });
    } finally {
      setConfirming(false);
    }
    if (!go) return;
    void actions.run(key, async () => {
      try {
        const r = await promoteGuestDrop(drop.id, { kb, sha256, tags: sentTags });
        onDecided(drop.id, { kind: "promoted", kb: r.kb, rel: r.rel, id: r.id });
      } catch (e) {
        if (e instanceof GuestApiError && e.type === DROP_BODY_CHANGED_TYPE) {
          // The stored text is no longer the text that was shown: read it again, decide nothing.
          const fresh = await read.reread();
          if (fresh !== null) setShown(fresh);
          throw new Error(DROP_CHANGED_TEXT);
        }
        throw e;
      }
    });
  };

  const onReject = () => {
    const text = reason.trim();
    void actions.run(key, async () => {
      await rejectGuestDrop(drop.id, text === "" ? undefined : text);
      onDecided(drop.id, { kind: "rejected" });
    });
  };

  return (
    <div className="kb-guests__drop" data-testid="guests-drop-panel" data-drop-id={drop.id}>
      {changed && (
        <p className="kb-guests__line kb-guests__warn" role="status" data-testid="guests-drop-changed">
          This drop changed.{" "}
          <button type="button" className="kb-guests__btn" data-testid="guests-drop-reload" onClick={() => void reload()}>
            Reload
          </button>
        </p>
      )}

      <section className="kb-guests__block" aria-labelledby={`${base}-who`} data-testid="guests-drop-who">
        <h4 id={`${base}-who`} className="kb-guests__block-h">
          WHO
        </h4>
        <p className="kb-guests__line">
          Filed by <strong>{cleanText(d.grant_label)}</strong> <span className="kb-guests__id">{cleanText(d.grant)}</span>,{" "}
          {agoText(d.created, now)} ({dateText(d.created, now)}), {bytesText(d.bytes)}.
        </p>
        {keyNote !== null && (
          <p className="kb-guests__line kb-guests__warn" data-testid="guests-drop-key-note">
            {keyNote}
          </p>
        )}
        {d.note !== undefined && d.note !== "" && (
          <p className="kb-guests__line" data-testid="guests-drop-note">
            Note: <GuestText text={d.note} />
          </p>
        )}
        {d.tags !== undefined && d.tags.length > 0 && (
          <p className="kb-guests__line" data-testid="guests-drop-tags">
            Tags:{" "}
            {d.tags.map((t, i) => (
              <span key={`${i}-${t}`}>
                <GuestText text={t} />{" "}
              </span>
            ))}
          </p>
        )}
      </section>

      <section className="kb-guests__block" aria-labelledby={`${base}-what`} data-testid="guests-drop-what">
        <h4 id={`${base}-what`} className="kb-guests__block-h">
          WHAT
        </h4>
        {body === undefined ? (
          <p className="kb-guests__quiet" data-testid="guests-drop-hidden">
            {pending ? DROP_TEXT_HIDDEN_TEXT : "The text of this drop is gone."}
          </p>
        ) : (
          <>
            <div className="kb-guests__segment" role="group" aria-label="How to read the text">
              <button
                type="button"
                className="kb-guests__btn"
                aria-pressed={view === "source"}
                data-testid="guests-view-source"
                onClick={() => setView("source")}
              >
                Source
              </button>
              <button
                type="button"
                className="kb-guests__btn"
                aria-pressed={view === "preview"}
                data-testid="guests-view-preview"
                onClick={() => setView("preview")}
              >
                Preview
              </button>
            </div>
            {view === "source" ? (
              <pre className="kb-guests__src" role="region" tabIndex={0} aria-labelledby={`${base}-what`} data-testid="guests-drop-source">
                {cleanBody(body)}
              </pre>
            ) : (
              <PreviewPane source={body} resetKey={d.sha256} />
            )}
          </>
        )}
      </section>

      {pending && (
        <section className="kb-guests__block" aria-labelledby={`${base}-decide`} data-testid="guests-drop-decide">
          <h4 id={`${base}-decide`} className="kb-guests__block-h">
            DECIDE
          </h4>
          {unfinished !== undefined && (
            <p className="kb-guests__line kb-guests__warn" role="note" data-testid="guests-unfinished">
              {unfinishedText(unfinished)}
            </p>
          )}
          {lockedGone && (
            <p className="kb-guests__line kb-guests__warn" role="note" data-testid="guests-unfinished-gone">
              {LOCKED_GONE_TEXT}
            </p>
          )}
          <div className="kb-guests__decide">
            <div className="kb-guests__promote">
              <label className="kb-guests__field">
                <span>Corpus</span>
                <select
                  className="kb-guests__select"
                  value={effective}
                  disabled={lockedKb !== undefined || busy}
                  data-testid="guests-promote-target"
                  onChange={(e) => setPicked(e.target.value)}
                >
                  <option value="">Choose a corpus</option>
                  {targets.map((t) => (
                    <option key={t.kb} value={t.kb}>
                      {cleanText(t.kb)}
                    </option>
                  ))}
                  {lockedGone && lockedKb !== undefined && <option value={lockedKb}>{cleanText(lockedKb)}</option>}
                </select>
              </label>
              {targets.length === 0 && (
                <p className="kb-guests__caption" data-testid="guests-no-targets">
                  No corpus can take a drop on this daemon.
                </p>
              )}
              {chosen !== undefined && (
                <p className="kb-guests__line" data-testid="guests-promote-folder">
                  {dropFolderLine(chosen)}
                </p>
              )}
              {audience !== null && (
                <p className="kb-guests__line kb-guests__warn" role="note" data-testid="guests-promote-audience">
                  {audience}
                </p>
              )}
              <label className="kb-guests__field">
                <span>Tags (optional, separated by commas)</span>
                <input
                  type="text"
                  className="kb-guests__input"
                  value={tagsText}
                  disabled={busy}
                  data-testid="guests-promote-tags"
                  onChange={(e) => setTagsText(e.target.value)}
                />
              </label>
              {tags.tooMany && (
                <p className="kb-guests__caption" role="note">
                  At most 8 tags.
                </p>
              )}
              <button
                type="button"
                className="kb-guests__btn"
                disabled={promoteDisabled}
                aria-describedby={!admitted ? `${base}-promote-note` : undefined}
                data-testid="guests-promote"
                onClick={() => void onPromote()}
              >
                Promote
              </button>
              {!admitted && (
                <p id={`${base}-promote-note`} className="kb-guests__caption" role="note" data-testid="guests-promote-caption">
                  {NOT_ADMITTED_PROMOTE_TEXT}
                </p>
              )}
            </div>

            <div className="kb-guests__reject">
              <button
                type="button"
                className="kb-guests__btn"
                aria-expanded={rejecting}
                disabled={rejectDisabled}
                data-testid="guests-reject"
                onClick={() => setRejecting((v) => !v)}
              >
                Reject
              </button>
              {unfinished !== undefined && (
                <p className="kb-guests__caption" role="note" data-testid="guests-reject-locked">
                  {unfinishedText(unfinished)}
                </p>
              )}
              {rejecting && !rejectDisabled && (
                <div className="kb-guests__reject-form" data-testid="guests-reject-form">
                  <label className="kb-guests__field">
                    <span>Reason (optional, one line)</span>
                    <input
                      type="text"
                      className="kb-guests__input"
                      maxLength={200}
                      value={reason}
                      data-testid="guests-reject-reason"
                      onChange={(e) => setReason(e.target.value)}
                    />
                  </label>
                  <p className="kb-guests__caption" data-testid="guests-reject-caption">
                    {REJECT_REASON_CAPTION}
                  </p>
                  <button type="button" className="kb-guests__btn" disabled={busy} data-testid="guests-reject-send" onClick={onReject}>
                    Reject this drop
                  </button>
                </div>
              )}
            </div>
          </div>
          {err && (
            <p className="kb-guests__err" role="alert" data-testid="guests-drop-error">
              {err}
            </p>
          )}
        </section>
      )}
      {!pending && (
        <p className="kb-guests__quiet" data-testid="guests-drop-not-pending">
          This drop is no longer waiting for you.
        </p>
      )}
    </div>
  );
}

export default DropPanel;
