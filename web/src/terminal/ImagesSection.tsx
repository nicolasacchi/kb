// The Images section of `/sessions/:sid`.
//
// Its heading is part of the page. Only the strip rides a chunk of its own (it pulls the picture cache and the
// lightbox), so nothing below the heading moves when that chunk arrives. The picture references are read once the
// section is open.

import { Suspense, lazy, useState } from "react";
import { useIdentity } from "../hooks/useArtifactHost";
import { useSessionImageRefs } from "./sessionImages";
import "./imagesStrip.css";

const ImagesStripView = lazy(() => import("./ImagesStrip").then((m) => ({ default: m.ImagesStripView })));

export function ImagesSection({ sid, open }: { sid: string; open: boolean }) {
  const [expanded, setExpanded] = useState(false);
  const active = open || expanded;
  const identity = useIdentity();
  const { refs, loading, error } = useSessionImageRefs(sid, active);
  const count = active && !loading && error === null ? refs.length : null;
  const wait = <p className="kb-imgs__empty">loading</p>;
  return (
    <details
      id="sec-images"
      data-testid="session-sec-images"
      open={open}
      className="kb-sp__sec"
      onToggle={(e) => setExpanded(e.currentTarget.open)}
    >
      <summary className="kb-sp__sum">{count === null ? "Images" : `Images · ${count}`}</summary>
      <div className="kb-sp__body">
        {!active ? null : loading ? (
          wait
        ) : error !== null ? (
          <p className="kb-imgs__empty">unavailable</p>
        ) : (
          <Suspense fallback={wait}>
            <ImagesStripView admitted={identity?.terminal_admitted === true} refs={refs} />
          </Suspense>
        )}
      </div>
    </details>
  );
}
