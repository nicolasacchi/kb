// FILEPICS - "Pictures in the conversation", a section of the Files tab (desktop rail and phone
// sheet: the same component). It reuses the session page's Images strip and
// the data it already reads (`GET /api/sessions/{sid}/view`, turns only) for
// the bound or presumed session; no new route and no new fetch path. kb keeps
// picture references, not pixels: a tile shows bytes only on an admitted
// browser whose media route can serve that sha, every other tile is a plain
// caption. The Files tab shows it only for a program that keeps them where they
// can be read (`keepsPictures`). Freshness is "as of the last capture", never live. All text is
// rendered as text nodes. No xterm import.

import { useEffect, useId, useState, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import { SESSION_CARD_KEY, useSessionCard } from "../../hooks/useSessionCard";
import { useIdentity } from "../../hooks/useArtifactHost";
import { PresumedCaption } from "../BindingChip";
import { ImagesStripView } from "../ImagesStrip";
import type { MediaCacheOptions } from "../gfx/media";
import { SESSION_IMAGES_KEY, useSessionImageRefs } from "../sessionImages";
import { LIVE_CAPTURE_HINT, NOT_CAPTURED_REASON, freshnessText } from "../rail/changes/changesModel";
import { useTermRail } from "../rail/context";

export function PicturesSection({ mediaOptions }: { mediaOptions?: MediaCacheOptions } = {}): ReactElement {
  const { sid, presumed } = useTermRail();
  const qc = useQueryClient();
  const hid = useId();
  const identity = useIdentity();
  const admitted = identity?.terminal_admitted === true;
  const { card, loading: cardLoading, error: cardError } = useSessionCard(sid ?? "");
  const pending = !!card?.capture_pending;
  // The view of a live-only session would only 404: hold the images query off
  // until the card says a capture exists.
  const ready = !!sid && !!card && !pending;
  const { refs, loading, error } = useSessionImageRefs(sid ?? "", ready);
  const [now, setNow] = useState<number>(() => Date.now());
  // A local re-render tick for the freshness caption: a timer, never a fetch.
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(t);
  }, []);

  let body: ReactElement;
  let fresh: ReactElement | null = null;
  if (!sid) {
    body = (
      <StateCard
        kind="empty"
        size="inline"
        title="No session linked yet"
        reason="A session appears here once the harness reports in for this terminal."
      />
    );
  } else if (cardLoading) {
    body = <StateCard kind="loading" size="inline" title="Loading pictures" />;
  } else if (cardError !== null || !card) {
    body = (
      <StateCard
        kind="degraded"
        size="inline"
        title="Could not load the pictures"
        actions={[
          {
            label: "Retry",
            key: "retry",
            onClick: () => void qc.invalidateQueries({ queryKey: SESSION_CARD_KEY(sid) }),
          },
        ]}
      />
    );
  } else if (pending) {
    body = <StateCard kind="empty" size="inline" title="Not captured yet" reason={NOT_CAPTURED_REASON} />;
  } else if (loading) {
    body = <StateCard kind="loading" size="inline" title="Loading pictures" />;
  } else if (error !== null) {
    body = (
      <StateCard
        kind="degraded"
        size="inline"
        title="Could not load the pictures"
        actions={[
          {
            label: "Retry",
            key: "retry",
            onClick: () => void qc.invalidateQueries({ queryKey: SESSION_IMAGES_KEY(sid) }),
          },
        ]}
      />
    );
  } else {
    fresh = (
      <>
        <p className="kb-filesrail__meta" data-testid="pics-fresh">
          {freshnessText(card.summary?.available ? card.summary.ended_at : null, now)}
        </p>
        <p className="kb-filesrail__hint">{LIVE_CAPTURE_HINT}</p>
      </>
    );
    body =
      refs.length === 0 ? (
        <StateCard kind="empty" size="inline" title="No pictures in this session" />
      ) : (
        <div className="kb-filesrail__pics">
          <ImagesStripView admitted={admitted} refs={refs} downloadable mediaOptions={mediaOptions} />
        </div>
      );
  }
  return (
    <section className="kb-filesrail__section" aria-labelledby={`${hid}-h`} data-testid="files-pictures">
      <h3 className="kb-filesrail__h" id={`${hid}-h`}>
        Pictures in the conversation
      </h3>
      {presumed ? <PresumedCaption className="kb-filesrail__hint" /> : null}
      {fresh}
      {body}
    </section>
  );
}
